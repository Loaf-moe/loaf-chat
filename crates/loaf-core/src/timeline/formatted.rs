//! A message's formatted text: its `formatted_body`, cut down to the HTML
//! the Matrix spec allows and Loaf draws.

use core::mem;

use ruma_html::{ElementAttributesSchemes, Html, ListBehavior, NodeData, NodeRef, PropertiesNames, SanitizerConfig};
use url::Url;

use super::names::Names;
use crate::session::UserId;

/// Elements whose words stand apart from what's around them.
const BLOCKS: [&str; 18] = [
    "blockquote",
    "br",
    "caption",
    "details",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "li",
    "p",
    "pre",
    "summary",
    "td",
    "th",
];
/// Elements that have no closing tag.
const VOID: [&str; 2] = ["br", "hr"];
/// The schemes a link may go to.
const LINKED: [&str; 3] = ["http", "https", "mailto"];
/// Where a matrix.to link to a person starts.
pub(super) const MATRIX_TO: &str = "https://matrix.to/#/";
/// Where a `matrix:` URI to a person starts.
const MATRIX_USER: &str = "matrix:u/";

/// A message's formatted text as HTML that holds only what Loaf allows:
/// the spec's tags and attributes, links to the web and mail, no reply
/// fallback and no images, with its spoilers kept apart so each can be
/// shown covered or revealed, and its mentions of people so each can be
/// named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted(Vec<Part>);

/// A run of formatted text: HTML as it is, a spoiler, or a mention.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// HTML shown as it is.
    Html(String),
    /// A spoiler (`<span data-mx-spoiler>`).
    Spoiler(Spoiler),
    /// A link to a person.
    Mention(Mention),
}

/// A link to a person, and the name they go by.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mention {
    /// Who.
    user: UserId,
    /// The link's words, without their markup.
    written: String,
    /// The name they go by in the room, when Loaf knows it.
    name: Option<String>,
    /// Whether they are the account.
    you: bool,
}

/// A spoiler's words, and why they are hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spoiler {
    /// What the sender says it spoils, when they say.
    reason: Option<String>,
    /// Its HTML, shown when it is revealed.
    revealed: String,
    /// Its HTML with its links as their words, for under the cover, which
    /// is itself a link.
    covered: String,
}

impl Formatted {
    /// `html` as Loaf allows it; `None` when nothing in it would show.
    #[must_use]
    pub fn from_html(html: &str) -> Option<Self> {
        let parsed = Html::parse(html);
        // A disallowed tag's words stay; a script's or a style's are code.
        let config = SanitizerConfig::strict()
            .remove_reply_fallback()
            .remove_elements(["script", "style"])
            .allow_schemes(
                [ElementAttributesSchemes {
                    element: "a",
                    attr_schemes: &[PropertiesNames {
                        parent: "href",
                        properties: &["matrix"],
                    }],
                }],
                ListBehavior::Add,
            );
        parsed.sanitize_with(&config);
        let mut written = Written::new(Links::Kept, Spoilers::Apart);
        for node in parsed.children() {
            written.node(&node);
        }
        written.shows.then(|| Self(written.parts()))
    }

    /// `body`, a plain-text body, with its web links as links; `None` when
    /// it has none, so it stays plain words.
    #[must_use]
    pub fn from_plain(body: &str) -> Option<Self> {
        let mut html = String::with_capacity(body.len());
        let mut linked = false;
        for (index, line) in body.split('\n').enumerate() {
            if index > 0 {
                html.push_str("<br>");
            }
            for piece in line.split_inclusive(char::is_whitespace) {
                let word = piece.trim_end();
                match WebLink::in_word(word) {
                    Some(link) => {
                        linked = true;
                        html.push_str(&escaped(link.before, false));
                        html.push_str(r#"<a href=""#);
                        html.push_str(&escaped(link.url.as_str(), true));
                        html.push_str(r#"">"#);
                        html.push_str(&escaped(link.written, false));
                        html.push_str("</a>");
                        html.push_str(&escaped(link.after, false));
                    }
                    None => html.push_str(&escaped(word, false)),
                }
                html.push_str(piece.get(word.len()..).unwrap_or_default());
            }
        }
        if linked { Self::from_html(&html) } else { None }
    }

    /// `text` as plain words, its line breaks kept.
    #[must_use]
    pub fn plain(text: &str) -> Self {
        Self(vec![Part::Html(escaped(text, false).replace('\n', "<br>"))])
    }

    /// This text after `lead`, the name of `person`, and a space: an
    /// emote's line after its sender's name. The name is a
    /// `<span data-name>` around a link to them.
    #[must_use]
    pub fn led_by(&self, lead: &str, person: &UserId) -> Self {
        let mut parts = Vec::with_capacity(self.0.len().saturating_add(1));
        parts.push(Part::Html(format!(
            r#"<span data-name><a href="{MATRIX_TO}{}">{}</a></span> "#,
            link_safe(person.as_str()),
            escaped(lead, false)
        )));
        parts.extend(self.0.iter().cloned());
        Self(parts)
    }

    /// This text with each person it mentions named as `names` has them,
    /// and a mention of `you`, the account, told apart.
    #[must_use]
    pub(crate) fn named(mut self, names: &Names, you: Option<&UserId>) -> Self {
        for part in &mut self.0 {
            if let Part::Mention(mention) = part {
                mention.name = names.get(&mention.user).map(str::to_owned);
                mention.you = you == Some(&mention.user);
            }
        }
        self
    }

    /// Whether `other` reads the same as this, whatever the people
    /// mentioned are named now.
    #[must_use]
    pub fn reads_as(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|pair| match pair {
                (Part::Mention(one), Part::Mention(other)) => one.user == other.user && one.written == other.written,
                (one, other) => one == other,
            })
    }

    /// The HTML, with the spoilers `revealed` names shown and the rest
    /// covered. A mention is `<span data-mention>`, `data-mention="you"`
    /// for the account, around a link to its person that reads `@` and
    /// the name they go by, or its own words when Loaf knows no name, or
    /// their id when it has none. Spoilers are numbered from 0 in reading
    /// order. A covered spoiler is its reason, when it has one, in `<em>`,
    /// then a link to `#spoiler-N` around a `<span data-mx-spoiler>` that
    /// holds its words, N being its number.
    #[must_use]
    pub fn html(&self, revealed: impl Fn(usize) -> bool) -> String {
        let mut html = String::new();
        let mut number = 0;
        for part in &self.0 {
            match part {
                Part::Html(shown) => html.push_str(shown),
                Part::Mention(mention) => {
                    let name = mention.shown();
                    html.push_str(if mention.you {
                        "<span data-mention=\"you\">"
                    } else {
                        "<span data-mention>"
                    });
                    html.push_str("<a href=\"");
                    html.push_str(MATRIX_TO);
                    html.push_str(&link_safe(mention.user.as_str()));
                    html.push_str("\">@");
                    html.push_str(&escaped(name, false));
                    html.push_str("</a></span>");
                }
                Part::Spoiler(spoiler) => {
                    if revealed(number) {
                        html.push_str(&spoiler.revealed);
                    } else {
                        if let Some(reason) = &spoiler.reason {
                            html.push_str("<em>");
                            html.push_str(&escaped(reason, false));
                            html.push_str("</em> ");
                        }
                        html.push_str("<a href=\"#spoiler-");
                        html.push_str(&number.to_string());
                        html.push_str("\"><span data-mx-spoiler>");
                        html.push_str(&spoiler.covered);
                        html.push_str("</span></a>");
                    }
                    number = number.saturating_add(1);
                }
            }
        }
        html
    }
}

impl Formatted {
    /// The text as plain words on one line, for a glimpse of it: every
    /// run of whitespace, line breaks and block edges included, is one
    /// space. A mention reads `@` and the name [`Self::html`] gives it.
    /// A spoiler reads as its reason in brackets, or `[spoiler]`, never
    /// as its words.
    #[must_use]
    pub fn words(&self) -> String {
        let mut written = String::new();
        for part in &self.0 {
            match part {
                Part::Html(html) => {
                    for node in Html::parse(html).children() {
                        spaced_words(&node, &mut written);
                    }
                }
                Part::Mention(mention) => {
                    written.push('@');
                    written.push_str(mention.shown());
                }
                Part::Spoiler(spoiler) => {
                    written.push('[');
                    written.push_str(spoiler.reason.as_deref().unwrap_or("spoiler"));
                    written.push(']');
                }
            }
        }
        written.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

impl Mention {
    /// The name the mention shows: the one its person goes by, else its
    /// own words, else their id, without a leading `@`.
    fn shown(&self) -> &str {
        let written = self.written.trim().trim_start_matches('@');
        self.name.as_deref().unwrap_or(if written.is_empty() {
            self.user.as_str().trim_start_matches('@')
        } else {
            written
        })
    }
}

/// Writes `node`'s words to `written`, with a space at each line break
/// and around each block, so blocks don't run together.
fn spaced_words(node: &NodeRef, written: &mut String) {
    match node.data() {
        NodeData::Text(text) => written.push_str(&text.borrow()),
        NodeData::Element(element) => {
            let block = BLOCKS.contains(&&*element.name.local);
            if block {
                written.push(' ');
            }
            for child in node.children() {
                spaced_words(&child, written);
            }
            if block {
                written.push(' ');
            }
        }
        NodeData::Document | NodeData::Other => {
            for child in node.children() {
                spaced_words(&child, written);
            }
        }
    }
}

/// What becomes of a link as HTML is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    /// A link to the web or mail stays one.
    Kept,
    /// Every link is only its words.
    Words,
}

/// What becomes of a spoiler as HTML is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spoilers {
    /// Each is a part of its own.
    Apart,
    /// Each is only its words: inside another spoiler.
    Words,
}

/// HTML being written out of a sanitized tree.
struct Written {
    /// The parts finished so far.
    parts: Vec<Part>,
    /// The HTML written since the last part.
    html: String,
    /// Whether any of it shows: words that aren't only whitespace.
    shows: bool,
    /// What becomes of links.
    links: Links,
    /// What becomes of spoilers.
    spoilers: Spoilers,
}

impl Written {
    /// Nothing written yet, with `links` and `spoilers` as given.
    const fn new(links: Links, spoilers: Spoilers) -> Self {
        Self {
            parts: Vec::new(),
            html: String::new(),
            shows: false,
            links,
            spoilers,
        }
    }

    /// The parts written, the HTML since the last one included.
    fn parts(mut self) -> Vec<Part> {
        if !self.html.is_empty() {
            self.parts.push(Part::Html(self.html));
        }
        self.parts
    }

    /// `node`'s children written as HTML with `links`, inside a spoiler,
    /// and whether any of it shows.
    fn inside_spoiler(node: &NodeRef, links: Links) -> (String, bool) {
        let mut written = Self::new(links, Spoilers::Words);
        written.children(node);
        (written.html, written.shows)
    }

    /// Writes `node` and what it holds.
    fn node(&mut self, node: &NodeRef) {
        match node.data() {
            NodeData::Text(text) => self.text(&text.borrow()),
            NodeData::Element(element) => {
                let name = &*element.name.local;
                let attrs = element.attrs.borrow();
                let attr = |wanted: &str| {
                    attrs
                        .iter()
                        .find(|attr| &*attr.name.local == wanted)
                        .map(|attr| attr.value.to_string())
                };
                let spoiler = (name == "span").then(|| attr("data-mx-spoiler")).flatten();
                if name == "img" {
                    if let Some(alt) = attr("alt") {
                        self.text(&alt);
                    }
                } else if let Some(reason) = spoiler.as_deref().filter(|_| self.spoilers == Spoilers::Apart) {
                    let (revealed, shows) = Self::inside_spoiler(node, Links::Kept);
                    let (covered, _) = Self::inside_spoiler(node, Links::Words);
                    let reason = Some(reason.trim().to_owned()).filter(|reason| !reason.is_empty());
                    self.shows |= shows || reason.is_some();
                    if !self.html.is_empty() {
                        self.parts.push(Part::Html(mem::take(&mut self.html)));
                    }
                    self.parts.push(Part::Spoiler(Spoiler {
                        reason,
                        revealed,
                        covered,
                    }));
                } else if let Some(user) = (name == "a" && self.spoilers == Spoilers::Apart)
                    .then(|| attr("href").as_deref().and_then(person_linked))
                    .flatten()
                {
                    let written = words(node);
                    self.shows = true;
                    if !self.html.is_empty() {
                        self.parts.push(Part::Html(mem::take(&mut self.html)));
                    }
                    self.parts.push(Part::Mention(Mention {
                        user,
                        written,
                        name: None,
                        you: false,
                    }));
                } else if spoiler.is_some()
                    || (name == "a"
                        && (self.links == Links::Words
                            || !attr("href").is_some_and(|href| linked(&href) && person_linked(&href).is_none())))
                {
                    self.children(node);
                } else {
                    self.html.push('<');
                    self.html.push_str(name);
                    for kept in attrs.iter() {
                        self.html.push(' ');
                        self.html.push_str(&kept.name.local);
                        self.html.push_str("=\"");
                        self.html.push_str(&escaped(&kept.value, true));
                        self.html.push('"');
                    }
                    self.html.push('>');
                    if !VOID.contains(&name) {
                        self.children(node);
                        self.html.push_str("</");
                        self.html.push_str(name);
                        self.html.push('>');
                    }
                }
            }
            NodeData::Document | NodeData::Other => self.children(node),
        }
    }

    /// Writes what `node` holds.
    fn children(&mut self, node: &NodeRef) {
        for child in node.children() {
            self.node(&child);
        }
    }

    /// Writes `text` as text.
    fn text(&mut self, text: &str) {
        self.shows |= !text.trim().is_empty();
        self.html.push_str(&escaped(text, false));
    }
}

/// `id` with every byte a URL fragment can't hold as it is written `%XX`.
pub(super) fn link_safe(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"@:._~-=/+".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            for nibble in [byte >> 4_u8, byte & 0xF_u8] {
                out.extend(char::from_digit(u32::from(nibble), 16).map(|digit| digit.to_ascii_uppercase()));
            }
        }
    }
    out
}

/// The person a link to `href` names: a matrix.to link or a `matrix:` URI
/// to a user; `None` for any other link.
#[must_use]
pub fn person_linked(href: &str) -> Option<UserId> {
    let id = after(href, MATRIX_TO)
        .map(decoded)
        .or_else(|| after(href, MATRIX_USER).map(|rest| format!("@{}", decoded(rest))))?;
    let id = id.split(['?', '/']).next()?;
    id.starts_with('@').then(|| UserId::try_from(id).ok()).flatten()
}

/// What follows `start` in `text`, its case aside.
fn after<'text>(text: &'text str, start: &str) -> Option<&'text str> {
    text.get(..start.len())?
        .eq_ignore_ascii_case(start)
        .then(|| text.get(start.len()..))
        .flatten()
}

/// `text` with each `%XX` it holds decoded; as it is where that isn't
/// UTF-8.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if let Some((byte, left)) = (first == b'%').then(|| hex_byte(after)).flatten() {
            bytes.push(byte);
            rest = left;
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

/// The byte the two hex digits `text` starts with spell, and what follows.
fn hex_byte(text: &[u8]) -> Option<(u8, &[u8])> {
    let (digits, rest) = text.split_at_checked(2)?;
    let byte = u8::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()?;
    Some((byte, rest))
}

/// The words `node` holds, without their markup.
fn words(node: &NodeRef) -> String {
    match node.data() {
        NodeData::Text(text) => text.borrow().to_string(),
        NodeData::Element(_) | NodeData::Document | NodeData::Other => {
            node.children().map(|child| words(&child)).collect()
        }
    }
}

/// Whether a link to `href` may stay one.
fn linked(href: &str) -> bool {
    href.split_once(':')
        .is_some_and(|(scheme, _)| LINKED.iter().any(|linked| scheme.eq_ignore_ascii_case(linked)))
}

/// A web link in a word of plain text.
struct WebLink<'word> {
    /// The word before the link.
    before: &'word str,
    /// Where it goes.
    url: Url,
    /// The link as written.
    written: &'word str,
    /// The word after the link.
    after: &'word str,
}

impl<'word> WebLink<'word> {
    /// The web link in `word`, when it has one: punctuation or a `>`
    /// after it, and a closing bracket it didn't open, aren't part of it.
    fn in_word(word: &'word str) -> Option<Self> {
        let start = ["https://", "http://"]
            .iter()
            .filter_map(|scheme| word.find(scheme))
            .min()?;
        let (before, rest) = word.split_at_checked(start)?;
        let mut written = rest;
        loop {
            let last = written.chars().next_back()?;
            let unopened = last == ')' && written.matches('(').count() < written.matches(')').count();
            if !".,;:!?'\">".contains(last) && !unopened {
                break;
            }
            written = written.get(..written.len().saturating_sub(last.len_utf8()))?;
        }
        let url = Url::parse(written).ok()?;
        let web = matches!(url.scheme(), "http" | "https") && url.host_str().is_some();
        web.then(|| Self {
            before,
            url,
            written,
            after: rest.get(written.len()..).unwrap_or_default(),
        })
    }
}

/// `text` with what would read as markup escaped, and quotes too when it
/// goes `in_attribute`.
pub(super) fn escaped(text: &str, in_attribute: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if in_attribute => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::timeline::names::Names;

    /// What `html` becomes, every spoiler covered.
    fn allowed(html: &str) -> Option<String> {
        Formatted::from_html(html).map(|formatted| formatted.html(|_| false))
    }

    /// What `html` becomes with the spoilers `revealed` says shown.
    fn revealing(html: &str, revealed: impl Fn(usize) -> bool) -> String {
        Formatted::from_html(html).unwrap().html(revealed)
    }

    /// The words of `html`.
    fn words_of(html: &str) -> String {
        Formatted::from_html(html).unwrap().words()
    }

    #[test]
    fn words_are_one_line_with_blocks_and_breaks_as_spaces() {
        assert_eq!(
            words_of("<p>Hey <strong>can</strong> we</p><blockquote>fork<br>OOYE</blockquote>"),
            "Hey can we fork OOYE"
        );
    }

    #[test]
    fn words_read_entities_as_their_characters() {
        assert_eq!(words_of("a &amp; b &lt;c&gt;"), "a & b <c>");
    }

    #[test]
    fn words_cover_a_spoiler_with_its_reason() {
        assert_eq!(
            words_of(r#"the end: <span data-mx-spoiler="book 2">she lives</span>!"#),
            "the end: [book 2]!"
        );
    }

    #[test]
    fn words_cover_a_spoiler_without_a_reason() {
        assert_eq!(words_of("<span data-mx-spoiler>she lives</span>"), "[spoiler]");
    }

    #[test]
    fn words_name_a_mention_as_the_html_does() {
        let mut names = Names::default();
        names.rename(UserId::try_from("@mika:x.org").unwrap(), Some("Mika Park".to_owned()));
        let formatted = Formatted::from_html(r#"hi <a href="https://matrix.to/#/@mika:x.org">mika</a>"#)
            .unwrap()
            .named(&names, None);
        assert_eq!(formatted.words(), "hi @Mika Park");
    }

    #[test]
    fn a_bridged_embed_keeps_its_quote_bold_and_link() {
        let embed = r#"<blockquote><p><strong><a href="https://www.reddit.com/r/ClaudeAI/">r/ClaudeAI</a></strong></p>— Reddit</blockquote>"#;
        assert_eq!(allowed(embed).as_deref(), Some(embed));
    }

    #[test]
    fn a_tag_matrix_doesnt_allow_goes_with_its_script() {
        assert_eq!(
            allowed("<p>hi</p><script>alert(1)</script>").as_deref(),
            Some("<p>hi</p>")
        );
    }

    #[test]
    fn an_attribute_matrix_doesnt_allow_goes() {
        assert_eq!(allowed(r#"<p onclick="steal()">hi</p>"#).as_deref(), Some("<p>hi</p>"));
    }

    #[test]
    fn a_reply_fallback_goes() {
        let reply = "<mx-reply><blockquote>earlier</blockquote></mx-reply>now";
        assert_eq!(allowed(reply).as_deref(), Some("now"));
    }

    #[test]
    fn a_link_that_isnt_to_the_web_or_mail_keeps_only_its_words() {
        assert_eq!(
            allowed(r#"<a href="javascript:steal()">click</a> or <a href="mailto:a@b.example">mail</a>"#).as_deref(),
            Some(r#"click or <a href="mailto:a@b.example">mail</a>"#)
        );
    }

    #[test]
    fn an_image_is_its_alt_text() {
        assert_eq!(
            allowed(r#"hi <img data-mx-emoticon src="mxc://loaf.moe/x" alt=":bread&lt;:" height="32"> there"#)
                .as_deref(),
            Some("hi :bread&lt;: there")
        );
    }

    #[test]
    fn a_covered_spoiler_keeps_its_words_inside_its_link_and_cover() {
        assert_eq!(
            allowed("it was <span data-mx-spoiler>the <strong>butler</strong></span>").as_deref(),
            Some(r##"it was <a href="#spoiler-0"><span data-mx-spoiler>the <strong>butler</strong></span></a>"##)
        );
    }

    #[test]
    fn a_revealed_spoiler_is_its_words() {
        assert_eq!(
            revealing(
                "it was <span data-mx-spoiler>the <strong>butler</strong></span>",
                |_| true
            ),
            "it was the <strong>butler</strong>"
        );
    }

    #[test]
    fn a_covered_spoilers_reason_shows_before_it() {
        assert_eq!(
            allowed(r#"<span data-mx-spoiler=" book &lt;2&gt; ">twist</span>"#).as_deref(),
            Some(r##"<em>book &lt;2&gt;</em> <a href="#spoiler-0"><span data-mx-spoiler>twist</span></a>"##)
        );
    }

    #[test]
    fn a_reason_of_only_whitespace_shows_nothing() {
        assert_eq!(
            allowed(r#"<span data-mx-spoiler="  ">twist</span>"#).as_deref(),
            Some(r##"<a href="#spoiler-0"><span data-mx-spoiler>twist</span></a>"##)
        );
    }

    #[test]
    fn spoilers_are_numbered_in_order_and_revealed_one_by_one() {
        let html = "<span data-mx-spoiler>a</span>, <span data-mx-spoiler>b</span>";
        assert_eq!(
            revealing(html, |spoiler| spoiler == 1),
            r##"<a href="#spoiler-0"><span data-mx-spoiler>a</span></a>, b"##
        );
    }

    #[test]
    fn a_spoiler_inside_a_spoiler_counts_once() {
        let html = "<span data-mx-spoiler>a <span data-mx-spoiler>b</span></span>";
        assert_eq!(
            allowed(html).as_deref(),
            Some(r##"<a href="#spoiler-0"><span data-mx-spoiler>a b</span></a>"##)
        );
        assert_eq!(revealing(html, |spoiler| spoiler == 0), "a b");
    }

    #[test]
    fn a_link_in_a_covered_spoiler_keeps_only_its_words() {
        let html = r#"<span data-mx-spoiler>see <a href="https://loaf.moe/">here</a></span>"#;
        assert_eq!(
            allowed(html).as_deref(),
            Some(r##"<a href="#spoiler-0"><span data-mx-spoiler>see here</span></a>"##)
        );
        assert_eq!(revealing(html, |_| true), r#"see <a href="https://loaf.moe/">here</a>"#);
    }

    /// `html` with its mentions named from `members`, each a user id and
    /// the name they go by.
    fn named(html: &str, members: &[(&str, &str)]) -> String {
        let events: Vec<String> = members
            .iter()
            .map(|(user, name)| {
                serde_json::json!({
                    "type": "m.room.member",
                    "state_key": user,
                    "content": { "membership": "join", "displayname": name },
                })
                .to_string()
            })
            .collect();
        let names = Names::from_events(events.iter().map(String::as_str));
        Formatted::from_html(html).unwrap().named(&names, None).html(|_| false)
    }

    /// A pill linking to `user`, reading `words`.
    fn pill(user: &str, words: &str) -> String {
        format!(r#"<span data-mention><a href="https://matrix.to/#/{user}">{words}</a></span>"#)
    }

    /// A pill of the account, linking to `user`, reading `words`.
    fn own_pill(user: &str, words: &str) -> String {
        format!(r#"<span data-mention="you"><a href="https://matrix.to/#/{user}">{words}</a></span>"#)
    }

    #[test]
    fn a_mention_links_to_its_person_with_their_id_escaped() {
        assert_eq!(
            named(r#"<a href="https://matrix.to/#/%40mi%22ka%3Ax.org">mika</a>"#, &[]),
            pill("@mi%22ka:x.org", "@mika")
        );
    }

    #[test]
    fn a_link_to_a_person_names_them() {
        for (url, id) in [
            ("https://matrix.to/#/@mika:x.org", "@mika:x.org"),
            ("https://matrix.to/#/%40mika%3Ax.org?via=x.org", "@mika:x.org"),
            ("matrix:u/mika:x.org?action=chat", "@mika:x.org"),
        ] {
            assert_eq!(person_linked(url).as_ref().map(UserId::as_str), Some(id), "{url}");
        }
    }

    #[test]
    fn a_link_to_anything_else_names_nobody() {
        for url in [
            "https://matrix.to/#/#loaf:x.org",
            "https://matrix.to/#/!r:x.org/$e",
            "https://example.org/@mika:x.org",
            "#spoiler-0",
        ] {
            assert_eq!(person_linked(url), None, "{url}");
        }
    }

    #[test]
    fn plain_words_are_escaped_with_their_line_breaks() {
        assert_eq!(Formatted::plain("1 < 2\nyes").html(|_| false), "1 &lt; 2<br>yes");
    }

    #[test]
    fn a_mention_of_the_account_is_a_mention_of_you() {
        let you = UserId::try_from("@alice:x.org").unwrap();
        let html = r#"<a href="https://matrix.to/#/@alice:x.org">alice</a> and <a href="https://matrix.to/#/@mika:x.org">mika</a>"#;
        let named = Formatted::from_html(html)
            .unwrap()
            .named(&Names::default(), Some(&you))
            .html(|_| false);
        assert_eq!(
            named,
            format!(
                "{} and {}",
                own_pill("@alice:x.org", "@alice"),
                pill("@mika:x.org", "@mika")
            )
        );
    }

    #[test]
    fn a_link_to_a_person_is_a_mention_of_them_by_name() {
        assert_eq!(
            named(
                r#"hi <a href="https://matrix.to/#/@mika:x.org">mika</a>!"#,
                &[("@mika:x.org", "Mika")]
            ),
            format!("hi {}!", pill("@mika:x.org", "@Mika"))
        );
    }

    #[test]
    fn a_mention_of_someone_unnamed_reads_its_words() {
        assert_eq!(
            named(r#"<a href="https://matrix.to/#/@mika:x.org">@mika</a>"#, &[]),
            pill("@mika:x.org", "@mika")
        );
    }

    #[test]
    fn a_matrix_uri_to_a_person_is_a_mention() {
        assert_eq!(
            named(
                r#"<a href="matrix:u/mika:x.org?action=chat">mika</a>"#,
                &[("@mika:x.org", "Mika")]
            ),
            pill("@mika:x.org", "@Mika")
        );
    }

    #[test]
    fn an_encoded_link_to_a_person_is_a_mention() {
        assert_eq!(
            named(
                r#"<a href="https://matrix.to/#/%40mika%3Ax.org?via=x.org">mika</a>"#,
                &[("@mika:x.org", "Mika")]
            ),
            pill("@mika:x.org", "@Mika")
        );
    }

    #[test]
    fn a_link_to_a_room_or_event_stays_a_link() {
        let room = r#"<a href="https://matrix.to/#/#loaf:x.org">#loaf</a>"#;
        let event = r#"<a href="https://matrix.to/#/!r:x.org/$e">there</a>"#;
        assert_eq!(named(room, &[]), room);
        assert_eq!(named(event, &[]), event);
    }

    #[test]
    fn a_wordless_mention_of_someone_unnamed_reads_their_id() {
        assert_eq!(
            named(r#"hi <a href="https://matrix.to/#/@mika:x.org"> </a>"#, &[]),
            format!("hi {}", pill("@mika:x.org", "@mika:x.org"))
        );
    }

    #[test]
    fn a_mentions_own_words_read_as_text() {
        assert_eq!(
            named(
                r#"<a href="https://matrix.to/#/@mika:x.org"><strong>mi&lt;ka</strong></a>"#,
                &[]
            ),
            pill("@mika:x.org", "@mi&lt;ka")
        );
    }

    #[test]
    fn a_mentioned_name_reads_as_text() {
        assert_eq!(
            named(
                r#"<a href="https://matrix.to/#/@mika:x.org">mika</a>"#,
                &[("@mika:x.org", "<b>Mika</b>")]
            ),
            pill("@mika:x.org", "@&lt;b&gt;Mika&lt;/b&gt;")
        );
    }

    #[test]
    fn a_mention_inside_a_spoiler_is_its_words() {
        let html = r#"<span data-mx-spoiler>ask <a href="https://matrix.to/#/@mika:x.org">mika</a></span>"#;
        assert_eq!(revealing(html, |_| true), "ask mika");
    }

    #[test]
    fn text_reads_as_itself_whatever_its_mentions_are_named() {
        let html = r#"hi <a href="https://matrix.to/#/@mika:x.org">mika</a>"#;
        let names = |name: &str| {
            let event = serde_json::json!({
                "type": "m.room.member",
                "state_key": "@mika:x.org",
                "content": { "membership": "join", "displayname": name },
            })
            .to_string();
            Names::from_events([event.as_str()])
        };
        let before = Formatted::from_html(html).unwrap().named(&names("Mika"), None);
        let after = Formatted::from_html(html).unwrap().named(&names("Miko"), None);
        assert!(before.reads_as(&after));
        assert!(!before.reads_as(&Formatted::from_html("hi mika").unwrap()));
    }

    #[test]
    fn a_lead_goes_first_as_text() {
        let led = Formatted::from_html("waves <strong>hard</strong>")
            .unwrap()
            .led_by("Mika <3", &UserId::try_from("@mika:x.org").unwrap());
        assert_eq!(
            led.html(|_| false),
            r#"<span data-name><a href="https://matrix.to/#/@mika:x.org">Mika &lt;3</a></span> waves <strong>hard</strong>"#
        );
    }

    #[test]
    fn a_lead_leaves_the_spoilers_numbers() {
        let led = Formatted::from_html("waves <span data-mx-spoiler>hard</span>")
            .unwrap()
            .led_by("Mika", &UserId::try_from("@mika:x.org").unwrap());
        assert_eq!(
            led.html(|_| false),
            r##"<span data-name><a href="https://matrix.to/#/@mika:x.org">Mika</a></span> waves <a href="#spoiler-0"><span data-mx-spoiler>hard</span></a>"##
        );
    }

    #[test]
    fn text_that_reads_as_markup_stays_text() {
        assert_eq!(
            allowed("<p>1 &lt; 2 &amp;&amp; &quot;yes&quot;</p>").as_deref(),
            Some("<p>1 &lt; 2 &amp;&amp; \"yes\"</p>")
        );
    }

    #[test]
    fn a_line_break_and_a_rule_stay_unclosed() {
        assert_eq!(allowed("a<br>b<hr>").as_deref(), Some("a<br>b<hr>"));
    }

    #[test]
    fn html_that_shows_nothing_is_none() {
        assert_eq!(allowed("  <p> </p><script>x</script> "), None);
    }

    #[test]
    fn a_link_in_plain_words_is_linked() {
        let linked = Formatted::from_plain("see https://loaf.moe/a?b=1&c=2 now").unwrap();

        assert_eq!(
            linked.html(|_| false),
            r#"see <a href="https://loaf.moe/a?b=1&amp;c=2">https://loaf.moe/a?b=1&amp;c=2</a> now"#
        );
    }

    #[test]
    fn punctuation_after_a_link_isnt_part_of_it() {
        let linked = Formatted::from_plain("(look: https://loaf.moe/x). ok? https://loaf.moe/y!").unwrap();

        assert_eq!(
            linked.html(|_| false),
            r#"(look: <a href="https://loaf.moe/x">https://loaf.moe/x</a>). ok? <a href="https://loaf.moe/y">https://loaf.moe/y</a>!"#
        );
    }

    #[test]
    fn a_link_in_angle_brackets_leaves_them_out() {
        let linked = Formatted::from_plain("<https://loaf.moe/x>").unwrap();

        assert_eq!(
            linked.html(|_| false),
            r#"&lt;<a href="https://loaf.moe/x">https://loaf.moe/x</a>&gt;"#
        );
    }

    #[test]
    fn a_link_with_its_own_brackets_keeps_them() {
        let linked = Formatted::from_plain("https://en.wikipedia.org/wiki/Loaf_(bread)").unwrap();

        assert_eq!(
            linked.html(|_| false),
            r#"<a href="https://en.wikipedia.org/wiki/Loaf_(bread)">https://en.wikipedia.org/wiki/Loaf_(bread)</a>"#
        );
    }

    #[test]
    fn plain_words_around_a_link_are_escaped_with_their_line_breaks() {
        let linked = Formatted::from_plain("1 < 2 & <b>\nhttp://loaf.moe").unwrap();

        assert_eq!(
            linked.html(|_| false),
            r#"1 &lt; 2 &amp; &lt;b&gt;<br><a href="http://loaf.moe/">http://loaf.moe</a>"#
        );
    }

    #[test]
    fn only_web_links_are_linked() {
        assert_eq!(
            Formatted::from_plain("ftp://loaf.moe/x javascript:alert(1) mailto:a@b"),
            None
        );
    }

    #[test]
    fn plain_words_without_a_link_stay_plain() {
        assert_eq!(Formatted::from_plain("just words, loaf.moe"), None);
    }
}
