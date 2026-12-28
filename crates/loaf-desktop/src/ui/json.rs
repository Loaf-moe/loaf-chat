//! JSON split into the parts a code view colours.

use core::ops::Range;

/// What a part of JSON is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonToken {
    /// An object's key.
    Key,
    /// A string value.
    String,
    /// A number.
    Number,
    /// `true`, `false` or `null`.
    Literal,
    /// `{`, `}`, `[`, `]`, `:` or `,`.
    Punctuation,
}

/// The parts of `json`, in order, each with its byte range. Whitespace
/// belongs to no part.
#[must_use]
pub fn tokens(json: &str) -> Vec<(Range<usize>, JsonToken)> {
    let mut found = Vec::new();
    let mut chars = json.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        let token = match first {
            '{' | '}' | '[' | ']' | ':' | ',' => JsonToken::Punctuation,
            '"' => {
                while let Some((_, inside)) = chars.next() {
                    match inside {
                        '\\' => drop(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
                let end = chars.peek().map_or(json.len(), |&(at, _)| at);
                let keyed = json.get(end..).is_some_and(|rest| rest.trim_start().starts_with(':'));
                if keyed { JsonToken::Key } else { JsonToken::String }
            }
            '-' | '0'..='9' => {
                while chars
                    .next_if(|&(_, next)| matches!(next, '0'..='9' | '.' | 'e' | 'E' | '+' | '-'))
                    .is_some()
                {}
                JsonToken::Number
            }
            'a'..='z' => {
                while chars.next_if(|&(_, next)| next.is_ascii_lowercase()).is_some() {}
                JsonToken::Literal
            }
            // Whitespace, between parts.
            _ => continue,
        };
        let end = chars.peek().map_or(json.len(), |&(at, _)| at);
        found.push((start..end, token));
    }
    found
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// Each part of `json` as its text and kind; a part that doesn't start
    /// and end on a character's edge panics.
    fn parts(json: &str) -> Vec<(&str, JsonToken)> {
        tokens(json)
            .into_iter()
            .map(|(range, token)| (json.get(range).unwrap(), token))
            .collect()
    }

    #[test]
    fn a_key_is_told_from_a_string_value() {
        assert_eq!(
            parts(r#"{"body": "morning"}"#),
            [
                ("{", JsonToken::Punctuation),
                (r#""body""#, JsonToken::Key),
                (":", JsonToken::Punctuation),
                (r#""morning""#, JsonToken::String),
                ("}", JsonToken::Punctuation),
            ]
        );
    }

    #[test]
    fn a_number_is_one_part_with_its_sign_fraction_and_exponent() {
        assert_eq!(
            parts("[-12.5e+3, 0]"),
            [
                ("[", JsonToken::Punctuation),
                ("-12.5e+3", JsonToken::Number),
                (",", JsonToken::Punctuation),
                ("0", JsonToken::Number),
                ("]", JsonToken::Punctuation),
            ]
        );
    }

    #[test]
    fn true_false_and_null_are_literals() {
        assert_eq!(
            parts("[true, false, null]"),
            [
                ("[", JsonToken::Punctuation),
                ("true", JsonToken::Literal),
                (",", JsonToken::Punctuation),
                ("false", JsonToken::Literal),
                (",", JsonToken::Punctuation),
                ("null", JsonToken::Literal),
                ("]", JsonToken::Punctuation),
            ]
        );
    }

    #[test]
    fn an_escaped_quote_stays_inside_its_string() {
        assert_eq!(
            parts(r#"{"a": "say \"hi\"", "b": "\\"}"#),
            [
                ("{", JsonToken::Punctuation),
                (r#""a""#, JsonToken::Key),
                (":", JsonToken::Punctuation),
                (r#""say \"hi\"""#, JsonToken::String),
                (",", JsonToken::Punctuation),
                (r#""b""#, JsonToken::Key),
                (":", JsonToken::Punctuation),
                (r#""\\""#, JsonToken::String),
                ("}", JsonToken::Punctuation),
            ]
        );
    }

    #[test]
    fn non_ascii_text_keeps_its_parts_whole() {
        assert_eq!(
            parts(r#"{"名前": "🍞 loaf"}"#),
            [
                ("{", JsonToken::Punctuation),
                (r#""名前""#, JsonToken::Key),
                (":", JsonToken::Punctuation),
                (r#""🍞 loaf""#, JsonToken::String),
                ("}", JsonToken::Punctuation),
            ]
        );
    }

    #[test]
    fn a_key_on_its_own_line_before_its_colon_is_a_key() {
        let json = "{\n  \"content\" : {}\n}";
        assert_eq!(
            parts(json),
            [
                ("{", JsonToken::Punctuation),
                ("\"content\"", JsonToken::Key),
                (":", JsonToken::Punctuation),
                ("{", JsonToken::Punctuation),
                ("}", JsonToken::Punctuation),
                ("}", JsonToken::Punctuation),
            ]
        );
    }
}
