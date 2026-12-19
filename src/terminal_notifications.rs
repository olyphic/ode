//! Bounded one-shot OSC 777 notifications, written only by the terminal owner.
use std::time::{Duration, Instant};

use crate::config::Notifications;
use crate::desktop_notifications::PublicationPermit;

const TITLE_BYTES: usize = 256;
const BODY_BYTES: usize = 2048;
const LIFETIME: Duration = Duration::from_secs(5);

/// Prepared before mailbox admission; contains neither raw events nor account credentials.
pub(crate) struct TerminalNotification {
    title: String,
    body: Option<String>,
    base: Notifications,
    permit: PublicationPermit,
    expires: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome {
    Written,
    Expired,
    Suppressed,
    Retired,
    WriteFailed,
}

fn prepare(text: &str, limit: usize) -> String {
    let mut output = String::with_capacity(limit.min(text.len()));
    for ch in text.chars() {
        let ch = match ch {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' | ';' => ' ',
            ch if ch.is_control() => continue,
            ch => ch,
        };
        if output.len() + ch.len_utf8() > limit {
            break;
        }
        output.push(ch);
    }
    output
}

fn encode(title: &str, body: Option<&str>) -> Vec<u8> {
    let body = body.unwrap_or_default();
    let mut frame = Vec::with_capacity(title.len() + body.len() + 20);
    frame.extend_from_slice(b"\x1b]777;notify;");
    frame.extend_from_slice(title.as_bytes());
    frame.push(b';');
    frame.extend_from_slice(body.as_bytes());
    frame.extend_from_slice(b"\x1b\\");
    frame
}

impl TerminalNotification {
    /// The caller has admitted terminal delivery and removed the body when previews are off.
    pub(crate) fn new(
        summary: &str,
        body: Option<&str>,
        mut base: Notifications,
        permit: PublicationPermit,
    ) -> Self {
        // A sound hint belongs only to the desktop adapter; don't queue an unbounded copy.
        base.sound_hint = None;
        Self {
            title: prepare(summary, TITLE_BYTES),
            body: body.map(|body| prepare(body, BODY_BYTES)),
            base,
            permit,
            expires: Instant::now() + LIFETIME,
        }
    }

    pub(crate) fn write(self, write: impl FnOnce(&[u8]) -> std::io::Result<()>) -> DeliveryOutcome {
        self.permit
            .with_active(|| {
                if Instant::now() >= self.expires {
                    return DeliveryOutcome::Expired;
                }
                let current = crate::profile_settings::notifications(&self.base);
                if !current.enabled || !current.channels.terminal {
                    return DeliveryOutcome::Suppressed;
                }
                let body = self.body.as_deref().filter(|_| current.show_message);
                let frame = encode(&self.title, body);
                match write(&frame) {
                    Ok(()) => DeliveryOutcome::Written,
                    Err(_) => DeliveryOutcome::WriteFailed,
                }
            })
            .unwrap_or(DeliveryOutcome::Retired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_notifications::AccountIdentity;

    fn producer() -> crate::desktop_notifications::Producer {
        // Uses the native service only as a lifetime authority: never starts its worker.
        crate::desktop_notifications::service().producer(AccountIdentity {
            registry: std::path::PathBuf::from("/synthetic/terminal-notification"),
            account_id: format!("{:?}", std::thread::current().id()),
        })
    }

    fn settings() -> Notifications {
        let mut settings = Notifications { enabled: true, ..Default::default() };
        settings.channels.terminal = true;
        settings
    }

    #[test]
    fn preparation_removes_protocol_injection_and_flattens_lines() {
        assert_eq!(prepare("a;\x1b]777;notify;x\x07\u{009c}\n\rb", 100), "a ]777 notify x  b");
        assert_eq!(prepare("\x00\x1b\x07\u{009c}", 100), "");
        assert_eq!(encode("Title", Some("Body")), b"\x1b]777;notify;Title;Body\x1b\\");
    }

    #[test]
    fn huge_single_grapheme_and_unicode_are_bounded_before_enqueue() {
        let owner = producer();
        let huge = "\u{0301}".repeat(100_000);
        let intent =
            TerminalNotification::new(&huge, Some(&huge), settings(), owner.publication_permit());
        assert_eq!(intent.title.len(), TITLE_BYTES);
        assert_eq!(intent.body.as_ref().unwrap().len(), BODY_BYTES);
        assert!(encode(&intent.title, intent.body.as_deref()).len() <= 4096);
        assert_eq!(prepare("🙂🙂", 5), "🙂");
    }

    #[test]
    fn absent_preview_has_no_fallback_and_cannot_be_restored() {
        let owner = producer();
        let mut base = settings();
        base.show_message = false;
        let intent = TerminalNotification::new("title", None, base, owner.publication_permit());
        assert!(intent.body.is_none());
        assert_eq!(
            intent.write(|frame| {
                assert_eq!(frame, b"\x1b]777;notify;title;\x1b\\");
                Ok(())
            }),
            DeliveryOutcome::Written
        );
    }

    #[test]
    fn retired_expired_and_failed_writes_are_distinct() {
        let owner = producer();
        let mut expired =
            TerminalNotification::new("title", None, settings(), owner.publication_permit());
        expired.expires = Instant::now();
        assert_eq!(expired.write(|_| panic!("expired")), DeliveryOutcome::Expired);
        let failed =
            TerminalNotification::new("title", None, settings(), owner.publication_permit());
        assert_eq!(
            failed.write(|_| Err(std::io::Error::other("synthetic"))),
            DeliveryOutcome::WriteFailed
        );
        let retired =
            TerminalNotification::new("title", None, settings(), owner.publication_permit());
        owner.retire();
        assert_eq!(retired.write(|_| panic!("retired")), DeliveryOutcome::Retired);
    }

    #[test]
    fn current_profile_can_enable_terminal_over_disabled_account_defaults() {
        let owner = producer();
        let profile = serde_json::from_value(serde_json::json!({"notifications":{
            "enabled":true, "channels":["terminal"]
        }}))
        .unwrap();
        crate::profile_settings::activate(
            std::path::Path::new("terminal-test.lua"),
            "enabled",
            &profile,
        );
        let intent = TerminalNotification::new(
            "title",
            Some("body"),
            Notifications::default(),
            owner.publication_permit(),
        );
        assert_eq!(
            intent.write(|frame| {
                assert_eq!(frame, b"\x1b]777;notify;title;body\x1b\\");
                Ok(())
            }),
            DeliveryOutcome::Written
        );
        crate::profile_settings::clear();
    }

    #[test]
    fn queued_output_observes_more_restrictive_live_preferences() {
        for (index, patch) in [
            serde_json::json!({"enabled":false, "channels":["terminal"]}),
            serde_json::json!({"enabled":true, "channels":[]}),
            serde_json::json!({"enabled":true, "channels":["terminal"], "show_message":false}),
        ]
        .into_iter()
        .enumerate()
        {
            let owner = producer();
            let intent = TerminalNotification::new(
                "title",
                Some("secret"),
                settings(),
                owner.publication_permit(),
            );
            let profile =
                serde_json::from_value(serde_json::json!({"notifications":patch})).unwrap();
            crate::profile_settings::activate(
                std::path::Path::new("terminal-test.lua"),
                "restricted",
                &profile,
            );
            let outcome = intent.write(|frame| {
                assert!(!String::from_utf8_lossy(frame).contains("secret"));
                Ok(())
            });
            assert_eq!(
                outcome,
                if index == 2 {
                    DeliveryOutcome::Written
                } else {
                    DeliveryOutcome::Suppressed
                }
            );
            crate::profile_settings::clear();
        }
    }
}
