//! A message's formatted text: its `formatted_body`, cut down to the HTML
//! the Matrix spec allows and Loaf draws.

use ruma_html::{Html, NodeData, NodeRef, SanitizerConfig};
use url::Url;

/// Elements that have no closing tag.
const VOID: [&str; 2] = ["br", "hr"];
/// The schemes a link may go to.
const LINKED: [&str; 3] = ["http", "https", "mailto"];

/// A message's formatted text as HTML that holds only what Loaf allows:
/// the spec's tags and attributes, links to the web and mail, no reply
/// fallback, no images and no spoiler's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted(String);

impl Formatted {
    /// `html` as Loaf allows it; `None` when nothing in it would show.
    #[must_use]
    pub fn from_html(html: &str) -> Option<Self> {
        let parsed = Html::parse(html);
        // A disallowed tag's words stay; a script's or a style's are code.
        let config = SanitizerConfig::strict()
            .remove_reply_fallback()
            .remove_elements(["script", "style"]);
        parsed.sanitize_with(&config);
        let mut written = Written::default();
        for node in parsed.children() {
            written.node(&node);
        }
        written.shows.then_some(Self(written.html))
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

    /// The HTML.
    #[must_use]
    pub fn html(&self) -> &str {
        &self.0
    }
}

/// HTML being written out of a sanitized tree.
#[derive(Default)]
struct Written {
    /// What is written so far.
    html: String,
    /// Whether any of it shows: words that aren't only whitespace.
    shows: bool,
}

impl Written {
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
                if name == "img" {
                    if let Some(alt) = attr("alt") {
                        self.text(&alt);
                    }
                } else if name == "span" && attr("data-mx-spoiler").is_some() {
                    self.html.push_str("<em>spoiler</em>");
                    self.shows = true;
                } else if name == "a" && !attr("href").is_some_and(|href| linked(&href)) {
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
fn escaped(text: &str, in_attribute: bool) -> String {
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

    /// What `html` becomes.
    fn allowed(html: &str) -> Option<String> {
        Formatted::from_html(html).map(|formatted| formatted.html().to_owned())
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
    fn a_spoilers_words_are_hidden() {
        assert_eq!(
            allowed(r#"it was <span data-mx-spoiler="plot">the butler</span>"#).as_deref(),
            Some("it was <em>spoiler</em>")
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
            linked.html(),
            r#"see <a href="https://loaf.moe/a?b=1&amp;c=2">https://loaf.moe/a?b=1&amp;c=2</a> now"#
        );
    }

    #[test]
    fn punctuation_after_a_link_isnt_part_of_it() {
        let linked = Formatted::from_plain("(look: https://loaf.moe/x). ok? https://loaf.moe/y!").unwrap();

        assert_eq!(
            linked.html(),
            r#"(look: <a href="https://loaf.moe/x">https://loaf.moe/x</a>). ok? <a href="https://loaf.moe/y">https://loaf.moe/y</a>!"#
        );
    }

    #[test]
    fn a_link_in_angle_brackets_leaves_them_out() {
        let linked = Formatted::from_plain("<https://loaf.moe/x>").unwrap();

        assert_eq!(
            linked.html(),
            r#"&lt;<a href="https://loaf.moe/x">https://loaf.moe/x</a>&gt;"#
        );
    }

    #[test]
    fn a_link_with_its_own_brackets_keeps_them() {
        let linked = Formatted::from_plain("https://en.wikipedia.org/wiki/Loaf_(bread)").unwrap();

        assert_eq!(
            linked.html(),
            r#"<a href="https://en.wikipedia.org/wiki/Loaf_(bread)">https://en.wikipedia.org/wiki/Loaf_(bread)</a>"#
        );
    }

    #[test]
    fn plain_words_around_a_link_are_escaped_with_their_line_breaks() {
        let linked = Formatted::from_plain("1 < 2 & <b>\nhttp://loaf.moe").unwrap();

        assert_eq!(
            linked.html(),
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
