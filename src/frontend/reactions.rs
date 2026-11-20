//! Emoji choices for the reaction picker; choices carry no conversation or event state.
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub emoji: String,
    pub label: String,
}

const COMMON: [&str; 20] = [
    "👍", "❤️", "😂", "🎉", "😍", "😮", "😢", "😡", "👀", "🙏", "✅", "🚀", "💯", "🤔", "👏", "🔥",
    "🙌", "💪", "😎", "👎",
];
const MAX_CHOICES: usize = 40;

fn choice(emoji: &emojis::Emoji) -> Choice {
    Choice {
        emoji: emoji.as_str().into(),
        label: emoji.name().into(),
    }
}

/// Search names and GitHub shortcode aliases, with an exact pasted emoji or shortcode first.
/// A complete pasted emoji can include skin tones or a ZWJ sequence, even though the search
/// iterator contains only the default skin-tone versions.
pub fn choices(query: &str) -> Vec<Choice> {
    let trimmed = query.trim();
    let query = trimmed.trim_matches(':').to_lowercase();
    if query.is_empty() {
        return COMMON.iter().filter_map(|emoji| emojis::get(emoji)).map(choice).collect();
    }
    let words = query.replace(['_', '-'], " ");
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    if let Some(emoji) = emojis::get(trimmed).or_else(|| emojis::get_by_shortcode(&query)) {
        seen.insert(emoji.as_str());
        result.push(choice(emoji));
    }
    let mut matches: Vec<_> = emojis::iter()
        .filter_map(|emoji| {
            let name = emoji.name().to_lowercase();
            let name_match = name.contains(&words);
            let shortcode_match = emoji.shortcodes().any(|alias| alias.contains(&query));
            if !name_match && !shortcode_match {
                return None;
            }
            let prefix = name.starts_with(&words) ||
                emoji.shortcodes().any(|alias| alias.starts_with(&query));
            Some((!prefix, name, emoji))
        })
        .collect();
    matches.sort_by(|a, b| (&a.0, &a.1, a.2.as_str()).cmp(&(&b.0, &b.1, b.2.as_str())));
    for (_, _, emoji) in matches {
        if seen.insert(emoji.as_str()) {
            result.push(choice(emoji));
        }
        if result.len() == MAX_CHOICES {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_choices_are_varied_unique_and_named() {
        let choices = choices("");
        assert_eq!(choices.len(), 20);
        assert_eq!(
            choices.iter().map(|choice| &choice.emoji).collect::<HashSet<_>>().len(),
            choices.len()
        );
        assert!(
            choices
                .iter()
                .all(|choice| emojis::get(&choice.emoji).is_some() && !choice.label.is_empty())
        );
        assert!(choices.iter().any(|choice| choice.emoji == "🎉"));
        assert!(choices.iter().any(|choice| choice.emoji == "👀"));
    }

    #[test]
    fn shortcode_aliases_and_name_searches_find_full_emoji_catalog() {
        assert_eq!(choices(" :tada: ")[0].emoji, "🎉");
        assert_eq!(choices(":+1:")[0].emoji, "👍");
        assert_eq!(choices("ROCKET")[0].emoji, "🚀");
        assert!(choices("sleeping").iter().any(|choice| choice.emoji == "😴"));
        assert!(choices("red heart").iter().any(|choice| choice.emoji == "❤️"));
        assert_eq!(choices("face").len(), MAX_CHOICES);
        assert!(choices("not_a_real_emoji_987654").is_empty());
    }

    #[test]
    fn pasted_emoji_keep_skin_tones_and_joined_sequences() {
        for emoji in ["👍🏽", "👩🏽‍💻", "👨‍👩‍👧‍👦", "🏳️‍🌈"]
        {
            let choices = choices(emoji);
            assert_eq!(choices.first().map(|choice| choice.emoji.as_str()), Some(emoji));
        }
        assert!(choices("plain arbitrary text").is_empty());
    }
}
