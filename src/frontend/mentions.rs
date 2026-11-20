//! Mention completion works in UTF-8 byte offsets; native editor cell conversion stays at the UI boundary.
use std::collections::HashSet;

use super::model::MemberItem;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MentionQuery {
    pub start: usize,
    pub end: usize,
    /// Text between `@` and the cursor; the rest of a token is still replaced on completion.
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Completion {
    pub text: String,
    pub cursor: usize,
    pub member: MemberItem,
}

fn token_character(character: char) -> bool {
    !character.is_whitespace() &&
        !character.is_control() &&
        !matches!(
            character,
            ',' | ';' |
                '!' |
                '?' |
                '(' |
                ')' |
                '[' |
                ']' |
                '{' |
                '}' |
                '<' |
                '>' |
                '"' |
                '\'' |
                '`' |
                '*' |
                '~' |
                '|'
        )
}

fn boundary(character: char) -> bool {
    character.is_whitespace() ||
        matches!(
            character,
            '(' | '[' | '{' | '>' | ',' | '!' | '?' | ';' | ':' | '"' | '\'' | '*' | '~'
        )
}

pub(super) fn in_code(prefix: &str) -> bool {
    let mut fence: Option<(char, usize)> = None;
    let mut inline: Option<usize> = None;
    for line in prefix.split_inclusive('\n') {
        let trimmed = line.trim_start_matches(' ');
        let indentation = line.len() - trimmed.len();
        let marker = trimmed.chars().next();
        let count = marker.map_or(0, |marker| {
            trimmed.chars().take_while(|character| *character == marker).count()
        });
        if indentation <= 3 && matches!(marker, Some('`' | '~')) && count >= 3 && inline.is_none() {
            match fence {
                None => fence = Some((marker.unwrap(), count)),
                Some((opening, length)) if Some(opening) == marker && count >= length => {
                    fence = None
                },
                _ => {},
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        // Indented code is ignored on the line containing the mention.
        if !line.ends_with('\n') && (indentation >= 4 || line.starts_with('\t')) {
            return true;
        }
        let mut characters = line.chars().peekable();
        let mut escaped = false;
        while let Some(character) = characters.next() {
            if character == '\\' {
                escaped = !escaped;
                continue;
            }
            if character == '`' && !escaped {
                let mut length = 1;
                while characters.peek() == Some(&'`') {
                    characters.next();
                    length += 1;
                }
                match inline {
                    None => inline = Some(length),
                    Some(opening) if opening == length => inline = None,
                    _ => {},
                }
            }
            escaped = false;
        }
    }
    fence.is_some() || inline.is_some()
}

/// Find a mention token at the byte cursor without interpreting email addresses or Markdown code.
/// Invalid/interior UTF-8 offsets return None instead of splitting a character.
pub(super) fn query(text: &str, cursor: usize) -> Option<MentionQuery> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let start = text[..cursor].char_indices().rev().find_map(|(index, character)| {
        if character == '@' {
            Some(Some(index))
        } else if !token_character(character) {
            Some(None)
        } else {
            None
        }
    })??;
    if text[..start]
        .chars()
        .next_back()
        .is_some_and(|character| !boundary(character)) ||
        in_code(&text[..start])
    {
        return None;
    }
    let typed = &text[start + 1..cursor];
    if typed.contains('@') {
        return None;
    }
    let end = cursor +
        text[cursor..]
            .char_indices()
            .find(|(_, character)| !token_character(*character) || *character == '@')
            .map_or(text.len() - cursor, |(offset, _)| offset);
    Some(MentionQuery { start, end, query: typed.into() })
}

/// Joined-member matches are ordered by prefix relevance, name, and canonical ID, with no duplicates.
pub(super) fn suggestions(query: &MentionQuery, members: &[MemberItem]) -> Vec<MemberItem> {
    let needle = query.query.to_lowercase();
    let mut seen = HashSet::new();
    let mut result: Vec<_> = members
        .iter()
        .filter_map(|member| {
            if !seen.insert(member.user_id.as_str()) {
                return None;
            }
            let full = member.user_id.to_lowercase();
            let local = full
                .strip_prefix('@')
                .unwrap_or(&full)
                .split(':')
                .next()
                .unwrap_or_default();
            let name = member.display_name.to_lowercase();
            if !name.contains(&needle) && !local.contains(&needle) && !full.contains(&needle) {
                return None;
            }
            let rank = if name.starts_with(&needle) || local.starts_with(&needle) {
                0
            } else if full.starts_with(&needle) ||
                full.strip_prefix('@').is_some_and(|id| id.starts_with(&needle))
            {
                1
            } else {
                2
            };
            Some((rank, name, full, member.clone()))
        })
        .collect();
    result.sort_by(|left, right| (&left.0, &left.1, &left.2).cmp(&(&right.0, &right.1, &right.2)));
    result.into_iter().take(6).map(|(_, _, _, member)| member).collect()
}

/// Replace the whole current token, keeping surrounding Unicode and punctuation intact.
/// A following existing ASCII space is reused; otherwise a space is inserted after the ID.
pub(super) fn complete(text: &str, cursor: usize, member: &MemberItem) -> Option<Completion> {
    let token = query(text, cursor)?;
    let suffix = &text[token.end..];
    let separator = if suffix.starts_with(' ') { "" } else { " " };
    let mut completed = String::with_capacity(text.len() + member.user_id.len() + 1);
    completed.push_str(&text[..token.start]);
    completed.push_str(&member.user_id);
    completed.push_str(separator);
    completed.push_str(suffix);
    Some(Completion {
        cursor: token.start + member.user_id.len() + 1,
        text: completed,
        member: member.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn member(id: &str, name: &str) -> MemberItem {
        MemberItem {
            user_id: id.into(),
            display_name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn cursor_query_accepts_word_boundaries_and_replaces_the_whole_token() {
        let text = "Hi (@alice), then @bob";
        let cursor = text.find("alice").unwrap() + 3;
        let result = query(text, cursor).unwrap();
        assert_eq!(result.query, "ali");
        assert_eq!(&text[result.start..result.end], "@alice");
        let completed = complete(text, cursor, &member("@alice:example.org", "Alice")).unwrap();
        assert_eq!(completed.text, "Hi (@alice:example.org ), then @bob");
        assert_eq!(&completed.text[..completed.cursor], "Hi (@alice:example.org ");
    }

    #[test]
    fn email_addresses_full_ids_followed_by_space_and_escaped_tokens_do_not_open_completion() {
        for text in [
            "mail name@example.org",
            "@alice:example.org ",
            "\\@alice",
            "https://example.org/@alice",
            "word@alice",
            "@alice,",
            "@alice\n",
        ] {
            assert!(query(text, text.len()).is_none(), "{text}");
        }
        assert_eq!(query("hello @", 7).unwrap().query, "");
    }

    #[test]
    fn markdown_inline_fenced_and_indented_code_do_not_suggest() {
        for text in [
            "`@alice",
            "``a ` @alice",
            "```rust\n@alice",
            "~~~\n@alice",
            "    @alice",
            "\t@alice",
        ] {
            assert!(query(text, text.len()).is_none(), "{text}");
        }
        for text in [
            "`code` @alice",
            "```rust\ncode\n```\n@alice",
            "~~~\ncode\n~~~\n@alice",
            "\\`not code @alice",
        ] {
            assert!(query(text, text.len()).is_some(), "{text}");
        }
    }

    #[test]
    fn completion_preserves_unicode_multiline_text_and_reuses_following_space() {
        let text = "👩🏽‍💻 café\n你好 @álvaro後 suffix";
        let cursor = text.find("varo").unwrap();
        let completed = complete(text, cursor, &member("@alvaro:example.org", "Álvaro")).unwrap();
        assert_eq!(completed.text, "👩🏽‍💻 café\n你好 @alvaro:example.org suffix");
        assert_eq!(&completed.text[completed.cursor..], "suffix");
        assert!(query("🌿 @alice", 1).is_none());
        assert!(query("🌿 @alice", 100).is_none());
    }

    #[test]
    fn suggestions_match_names_localparts_full_ids_and_are_stable_bounded_and_unique() {
        let people = vec![
            member("@zed:elsewhere.org", "Alice Z"),
            member("@alice:example.org", "Alice"),
            member("@malice:example.org", "Malice"),
            member("@alice:example.org", "Duplicate"),
        ];
        let query = query("@ALI", 4).unwrap();
        let result = suggestions(&query, &people);
        assert_eq!(result.iter().map(|member| member.user_id.as_str()).collect::<Vec<_>>(), [
            "@alice:example.org",
            "@zed:elsewhere.org",
            "@malice:example.org"
        ]);
        assert_eq!(suggestions(&super::query("@elsewhere", 10).unwrap(), &people).len(), 1);
        let many: Vec<_> = (0..20)
            .rev()
            .map(|index| member(&format!("@user{index:02}:example.org"), "Member"))
            .collect();
        let result = suggestions(&super::query("@", 1).unwrap(), &many);
        assert_eq!(result.len(), 6);
        assert_eq!(result[0].user_id, "@user00:example.org");
    }
}
