//! Owned terminal semantics shared by parsing, rendering and disclosure consumers.
use std::collections::HashSet;
use std::fmt;
use std::ops::Deref;

use sha2::{Digest, Sha256};

pub(crate) const SPOILER_PLACEHOLDER: &str = "[Spoiler]";
pub(crate) const FORMATTED_FALLBACK: &str = "[Formatted message]";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RichStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct RichRun {
    pub text: String,
    pub style: RichStyle,
    pub href: Option<String>,
    pub spoiler: bool,
}

impl fmt::Debug for RichRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RichRun")
            .field("style", &self.style)
            .field("linked", &self.href.is_some())
            .field("spoiler", &self.spoiler)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct RichBody {
    pub revision: [u8; 32],
    pub runs: Vec<RichRun>,
}

impl fmt::Debug for RichBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RichBody")
            .field("runs", &self.runs.len())
            .field("spoilers", &self.has_spoilers())
            .finish_non_exhaustive()
    }
}

/// Text available only to the explicit Edit action, never display/excerpt fallback.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct EditBody(String);

impl EditBody {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }
}

impl Deref for EditBody {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for EditBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EditBody([redacted])")
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct VisibleBody {
    pub runs: Vec<RichRun>,
    pub text: String,
    pub links: Vec<String>,
}

impl fmt::Debug for VisibleBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VisibleBody")
            .field("runs", &self.runs.len())
            .finish_non_exhaustive()
    }
}

/// One policy for terminal hyperlinks, menu discovery and actual external opening.
pub(crate) fn allowed_link(target: &str) -> bool {
    !target.is_empty() &&
        target.len() <= 512 &&
        !target.chars().any(|ch| ch.is_control() || ch.is_whitespace()) &&
        url::Url::parse(target).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
        })
}

/// Framed source identity, independent of pointer identity, event ID and timestamps.
pub(crate) fn source_revision(
    body: &str,
    format: Option<&str>,
    formatted_body: Option<&str>,
    strip_reply_fallback: bool,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"ode-rich-policy-1\0");
    for field in [Some(body), format, formatted_body] {
        digest.update([u8::from(field.is_some())]);
        if let Some(field) = field {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field.as_bytes());
        }
    }
    digest.update([u8::from(strip_reply_fallback)]);
    digest.finalize().into()
}

impl RichBody {
    pub(crate) fn has_spoilers(&self) -> bool {
        self.runs.iter().any(|run| run.spoiler && !run.text.is_empty())
    }

    /// Derive every consumer from exactly the same visible runs. Hidden destinations never
    /// survive through an empty/renamed link label or a style boundary inside a spoiler.
    pub(crate) fn visible(&self, reveal: bool) -> VisibleBody {
        let mut visible = VisibleBody::default();
        let mut hidden = false;
        let mut destinations = HashSet::new();
        for source in self.runs.iter().filter(|run| !run.text.is_empty()) {
            let run = if source.spoiler && !reveal {
                if hidden {
                    continue;
                }
                hidden = true;
                RichRun {
                    text: SPOILER_PLACEHOLDER.into(),
                    ..Default::default()
                }
            } else {
                hidden = false;
                RichRun {
                    text: source.text.clone(),
                    style: source.style,
                    href: source.href.as_ref().filter(|href| allowed_link(href)).cloned(),
                    spoiler: false,
                }
            };
            visible.text.push_str(&run.text);
            if let Some(href) = &run.href &&
                destinations.insert(href.clone())
            {
                visible.links.push(href.clone());
            }
            visible.runs.push(run);
        }
        visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concealed_runs_share_one_placeholder_and_never_keep_hidden_destinations() {
        let body = RichBody {
            runs: vec![
                RichRun { text: "Public ".into(), ..Default::default() },
                RichRun {
                    text: "PRIVATE_SECRET".into(),
                    spoiler: true,
                    ..Default::default()
                },
                RichRun {
                    text: " hidden label".into(),
                    style: RichStyle { bold: true, ..Default::default() },
                    href: Some("https://example.org/PRIVATE_HREF".into()),
                    spoiler: true,
                },
                RichRun {
                    text: " public link".into(),
                    href: Some("https://example.org/public".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let concealed = body.visible(false);
        assert_eq!(concealed.text, "Public [Spoiler] public link");
        assert_eq!(concealed.links, ["https://example.org/public"]);
        assert_eq!(
            concealed
                .runs
                .iter()
                .filter_map(|run| run.href.as_deref())
                .collect::<Vec<_>>(),
            ["https://example.org/public"]
        );
        let revealed = body.visible(true);
        assert!(revealed.text.contains("PRIVATE_SECRET"));
        assert_eq!(revealed.links[0], "https://example.org/PRIVATE_HREF");
        assert!(revealed.runs[2].style.bold);
        for debug in [
            format!("{body:?}"),
            format!("{:?}", body.runs),
            format!("{revealed:?}"),
            format!("{:?}", EditBody::new("PRIVATE_EDIT".into())),
        ] {
            assert!(!debug.contains("PRIVATE_"));
        }
    }

    #[test]
    fn revision_includes_href_source_reply_policy_and_optional_field_boundaries() {
        let plain = source_revision("abc", None, None, false);
        assert_ne!(plain, source_revision("abc", Some(""), None, false));
        assert_ne!(plain, source_revision("abc", None, None, true));
        assert_ne!(
            source_revision("ab", Some("c"), None, false),
            source_revision("a", Some("bc"), None, false)
        );
        assert_ne!(
            source_revision(
                "label",
                Some("org.matrix.custom.html"),
                Some("<a href='https://a.invalid'>label</a>"),
                false
            ),
            source_revision(
                "label",
                Some("org.matrix.custom.html"),
                Some("<a href='https://b.invalid'>label</a>"),
                false
            )
        );
    }

    #[test]
    fn rejected_destinations_never_enter_runs_or_link_actions() {
        for target in [
            "javascript:alert(1)",
            "file:///private",
            "mxc://example/a",
            "https://example.org/\x1b",
            "https://example.org/a b",
            "https://",
            "www.example.org",
        ] {
            assert!(!allowed_link(target), "{target:?}");
            let body = RichBody {
                runs: vec![RichRun {
                    text: "label".into(),
                    href: Some(target.into()),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let visible = body.visible(true);
            assert_eq!(visible.text, "label");
            assert!(visible.links.is_empty());
            assert!(visible.runs[0].href.is_none());
        }
        assert!(allowed_link("HTTPS://example.org/a?q=1&b=2"));
        assert!(!allowed_link(&format!("https://example.org/{}", "x".repeat(512))));
    }
}
