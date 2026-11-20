//! Shortcode completion uses UTF-8 byte offsets; native editor cells stay at the UI boundary.
use std::collections::HashSet;

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Query {
    pub start: usize,
    pub end: usize,
    /// Alias characters before the caret, excluding either colon.
    pub query: String,
    /// The complete token has a closing colon, possibly after the current caret.
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    pub emoji: String,
    /// Ready-to-display alias, including its surrounding colons.
    pub shortcode: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Completion {
    /// Replacement range in the original text.
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub cursor: usize,
}

fn alias_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '+')
}

fn boundary(prefix: &str) -> bool {
    let Some(previous) = prefix.graphemes(true).next_back() else {
        return true;
    };
    !previous.chars().any(|character| {
        character.is_alphanumeric() ||
            matches!(character, '_' | '-' | '+' | ':' | '/' | '\\' | '@' | '#' | '=' | '%' | '`')
    })
}

fn parse(text: &str, cursor: usize) -> Option<Query> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    // If the caret just passed a colon, scan the alias before that closing delimiter.
    let code_cursor = if text[..cursor].ends_with(':') {
        cursor.checked_sub(1)?
    } else {
        cursor
    };
    let start = text[..code_cursor].char_indices().rev().find_map(|(index, character)| {
        if character == ':' {
            Some(Some(index))
        } else if !alias_character(character) {
            Some(None)
        } else {
            None
        }
    })??;
    let prefix = &text[..start];
    let context = prefix.rsplit(char::is_whitespace).next().unwrap_or("");
    if !boundary(prefix) ||
        context.contains("://") ||
        context.contains('@') ||
        super::mentions::in_code(prefix)
    {
        return None;
    }
    let typed = &text[start + 1..code_cursor];
    if typed.is_empty() {
        return None;
    }
    let code_end = code_cursor +
        text[code_cursor..]
            .chars()
            .take_while(|character| alias_character(*character))
            .map(char::len_utf8)
            .sum::<usize>();
    let closed = text.as_bytes().get(code_end) == Some(&b':');
    Some(Query {
        start,
        end: code_end + usize::from(closed),
        query: typed.into(),
        closed,
    })
}

/// Suggest only after two typed alias characters; a full known one-letter alias can still expand
/// through `closed_completion`. URLs, addresses, literal word interiors and code stay untouched.
pub(super) fn query(text: &str, cursor: usize) -> Option<Query> {
    parse(text, cursor).filter(|token| token.query.len() >= 2)
}

/// Search the same emoji/alias catalog as the reaction picker. The best matching alias is shown
/// for each emoji, with exact aliases before prefixes, substrings, and descriptive-name matches.
pub(super) fn suggestions(query: &Query) -> Vec<Choice> {
    let needle = query.query.to_ascii_lowercase();
    if needle.len() < 2 {
        return Vec::new();
    }
    let words = needle.replace(['_', '-'], " ");
    let mut candidates = Vec::new();
    for emoji in emojis::iter() {
        let name = emoji.name().to_lowercase();
        let alias = emoji
            .shortcodes()
            .filter_map(|alias| {
                let rank = if alias == needle {
                    0
                } else if alias.starts_with(&needle) {
                    1
                } else if alias.contains(&needle) {
                    2
                } else if name.contains(&words) {
                    3
                } else {
                    return None;
                };
                Some((rank, alias.len(), alias))
            })
            .min();
        if let Some((rank, _, alias)) = alias {
            candidates.push((rank, alias.to_owned(), name, emoji.as_str()));
        }
    }
    candidates.sort();
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|(_, _, _, emoji)| seen.insert(*emoji))
        .take(6)
        .map(|(_, alias, label, emoji)| {
            Choice {
                emoji: emoji.into(),
                shortcode: format!(":{alias}:"),
                label: emojis::get(emoji).map_or(label, |emoji| emoji.name().into()),
            }
        })
        .collect()
}

fn replace(text: &str, token: Query, emoji: &str) -> Completion {
    let mut completed = String::with_capacity(text.len() + emoji.len());
    completed.push_str(&text[..token.start]);
    completed.push_str(emoji);
    completed.push_str(&text[token.end..]);
    Completion {
        start: token.start,
        end: token.end,
        cursor: token.start + emoji.len(),
        text: completed,
    }
}

/// Replace the whole token, including an existing closing colon and any remaining alias suffix.
/// No automatic space is inserted: punctuation, adjacent Unicode, and existing spaces survive.
pub(super) fn complete(text: &str, cursor: usize, choice: &Choice) -> Option<Completion> {
    let token = query(text, cursor)?;
    let emoji = emojis::get(&choice.emoji)?;
    Some(replace(text, token, emoji.as_str()))
}

/// Resolve an exact catalog alias only when its closing colon is directly before the caret.
/// Callers decide whether the user's latest edit actually typed that colon.
pub(super) fn closed_completion(text: &str, cursor: usize) -> Option<Completion> {
    let token = parse(text, cursor)?;
    if !token.closed || token.end != cursor || !text[..cursor].ends_with(':') {
        return None;
    }
    let emoji = emojis::get_by_shortcode(&token.query.to_ascii_lowercase())?;
    Some(replace(text, token, emoji.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(alias: &str) -> Choice {
        let emoji = emojis::get_by_shortcode(alias).unwrap();
        Choice {
            emoji: emoji.as_str().into(),
            shortcode: format!(":{alias}:"),
            label: emoji.name().into(),
        }
    }

    #[test]
    fn two_characters_open_completion_and_middle_edits_include_the_complete_closed_token() {
        assert!(query(":", 1).is_none());
        assert!(query(":t", 2).is_none());
        for text in [
            ":th",
            ":+1",
            ":-1",
            ":woman_technologist",
            ":non-potable_water",
        ] {
            let query = query(text, text.len()).unwrap();
            assert_eq!(query.query, &text[1..]);
            assert_eq!((query.start, query.end, query.closed), (0, text.len(), false));
        }
        let text = "Hi (:thumbsup:), then text";
        let cursor = text.find("thumb").unwrap() + 3;
        let query = query(text, cursor).unwrap();
        assert_eq!(query.query, "thu");
        assert!(query.closed);
        assert_eq!(&text[query.start..query.end], ":thumbsup:");
        let completed = complete(text, cursor, &choice("thumbsup")).unwrap();
        assert_eq!(completed.text, "Hi (👍), then text");
        assert_eq!(&completed.text[..completed.cursor], "Hi (👍");
    }

    #[test]
    fn known_closed_aliases_expand_but_unknown_names_and_partial_tokens_remain_literal() {
        for (alias, expected) in [
            ("thumbsup", "👍"),
            ("+1", "👍"),
            ("-1", "👎"),
            ("tada", "🎉"),
            ("v", "✌️"),
            ("woman_technologist", "👩‍💻"),
            ("t-rex", "🦖"),
            ("non-potable_water", "🚱"),
        ] {
            let text = format!(":{alias}:");
            assert_eq!(closed_completion(&text, text.len()).unwrap().text, expected);
        }
        let text = "Nice :THUMBSUP:!";
        assert_eq!(closed_completion(text, text.len() - 1).unwrap().text, "Nice 👍!");
        for text in [
            ":does_not_exist_987:",
            ":thumbsup",
            ":red heart:",
            ":thumbsup: ",
        ] {
            assert!(closed_completion(text, text.len()).is_none(), "{text}");
        }
        assert!(closed_completion(":thumbsup:", 5).is_none());
        assert!(closed_completion(":thumbsup:", 9).is_none());
    }

    #[test]
    fn urls_addresses_times_ipv6_escaped_tokens_and_word_interiors_are_not_shortcodes() {
        for text in [
            "https://example.org/:thumbsup",
            "https://example.org/(:thumbsup",
            "name@example.org(:thumbsup",
            "@alice:thumbsup",
            "@alice:example.org/:thumbsup",
            "12:34",
            "23:59:",
            "[2001:db8::face",
            "::face:",
            "word:thumbsup",
            "café:thumbsup",
            "e\u{301}:thumbsup",
            "\\:thumbsup",
            "C:\\:thumbsup",
        ] {
            assert!(query(text, text.len()).is_none(), "{text}");
            assert!(closed_completion(text, text.len()).is_none(), "{text}");
        }
        assert!(query("Hello,(:thumbsup", 16).is_some());
    }

    #[test]
    fn inline_fenced_and_indented_code_stays_literal_but_closed_code_allows_completion() {
        for text in [
            "`:thumbsup",
            "`` a ` :thumbsup",
            "```rust\n:thumbsup",
            "~~~\n:thumbsup",
            "    :thumbsup",
            "\t:thumbsup",
            "```\n:thumbsup:",
        ] {
            assert!(query(text, text.len()).is_none(), "{text}");
            assert!(closed_completion(text, text.len()).is_none(), "{text}");
        }
        for text in [
            "`code` :th",
            "```rust\ncode\n```\n:th",
            "~~~\ncode\n~~~\n:th",
            "\\`text :th",
        ] {
            assert!(query(text, text.len()).is_some(), "{text}");
        }
    }

    #[test]
    fn completion_preserves_utf8_suffixes_punctuation_newlines_and_existing_spaces() {
        let text = "👩🏽‍💻 café\n你好 :thumbsup:後, ok";
        let cursor = text.find("thumb").unwrap() + 2;
        let completed = complete(text, cursor, &choice("thumbsup")).unwrap();
        assert_eq!(completed.text, "👩🏽‍💻 café\n你好 👍後, ok");
        assert_eq!(&completed.text[completed.cursor..], "後, ok");
        assert_eq!(&text[completed.start..completed.end], ":thumbsup:");
        let text = ":tada: next";
        let completed = closed_completion(text, 6).unwrap();
        assert_eq!(completed.text, "🎉 next");
        assert_eq!(completed.cursor, "🎉".len());
        for cursor in [1, usize::MAX] {
            assert!(query("🌿 :th", cursor).is_none());
            assert!(closed_completion("🌿 :th", cursor).is_none());
        }
        assert!(
            complete(":th", 3, &Choice {
                emoji: "not emoji".into(),
                shortcode: ":bad:".into(),
                label: "bad".into()
            })
            .is_none()
        );
    }

    #[test]
    fn suggestions_rank_exact_aliases_before_prefixes_and_show_matching_unique_aliases() {
        for (text, expected) in [
            (":thumbsup", "👍"),
            (":+1", "👍"),
            (":-1", "👎"),
            (":rocket", "🚀"),
        ] {
            let query = query(text, text.len()).unwrap();
            let choices = suggestions(&query);
            assert_eq!(choices[0].emoji, expected);
            assert_eq!(choices[0].shortcode, format!("{}:", text));
        }
        let query = query(":hea", 4).unwrap();
        let choices = suggestions(&query);
        assert_eq!(choices, suggestions(&query));
        assert_eq!(choices.len(), 6);
        assert_eq!(
            choices.iter().map(|choice| &choice.emoji).collect::<HashSet<_>>().len(),
            choices.len()
        );
        let mut passed_prefix = false;
        for choice in &choices {
            let alias = choice.shortcode.trim_matches(':');
            assert_eq!(emojis::get_by_shortcode(alias).unwrap().as_str(), choice.emoji);
            if alias.starts_with("hea") {
                assert!(!passed_prefix);
            } else {
                passed_prefix = true;
            }
            assert!(!choice.label.is_empty());
        }
        assert!(suggestions(&super::query(":not_an_alias_987654", 20).unwrap()).is_empty());
    }
}
