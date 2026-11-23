//! Keep the complete URL attached to every wrapped cell through terminal OSC 8 hyperlinks.
use opentui::prelude::{Span, Style, Theme};

pub fn spans(body: &str, theme: Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut cursor = 0;
    for link in linkify::LinkFinder::new().links(body) {
        let url = link.as_str();
        let target = normalized(url);
        if link.kind() != &linkify::LinkKind::Url ||
            !crate::backend::rich_text::allowed_link(&target)
        {
            continue;
        }
        if cursor < link.start() {
            spans.push(Span::raw(body[cursor..link.start()].to_owned()));
        }
        spans.push(
            Span::styled(url.to_owned(), Style::new().fg(theme.accent).underline()).link(target),
        );
        cursor = link.end();
    }
    if cursor < body.len() {
        spans.push(Span::raw(body[cursor..].to_owned()));
    }
    spans
}

fn normalized(value: &str) -> String {
    if value.starts_with("www.") {
        format!("https://{value}")
    } else {
        value.to_owned()
    }
}
pub(super) fn destinations(body: &str) -> Vec<String> {
    linkify::LinkFinder::new()
        .links(body)
        .filter(|link| link.kind() == &linkify::LinkKind::Url)
        .map(|link| normalized(link.as_str()))
        .filter(|link| crate::backend::rich_text::allowed_link(link))
        .collect()
}

#[cfg(test)]
mod tests {
    use opentui::prelude::*;
    use opentui::testing::TestApp;

    use super::*;

    #[test]
    fn links_preserve_all_text_and_only_link_http_and_https() {
        let body = "Leading\t https://example.org/a?q=1&b=2\n\nemail@example.org ftp://example.org/file HTTP://example.net/end  trailing\n";
        let spans = spans(body, Theme::dark());
        assert_eq!(spans.iter().map(|span| span.content.as_ref()).collect::<String>(), body);
        let urls: Vec<_> = spans.iter().filter_map(|span| span.link.as_deref()).collect();
        assert_eq!(urls, ["https://example.org/a?q=1&b=2", "HTTP://example.net/end"]);
    }

    #[test]
    fn urls_over_native_limit_remain_complete_plain_text() {
        let url = format!("https://example.org/{}", "a".repeat(513));
        let body = format!("before {url}\nafter https://example.org/valid");
        let spans = spans(&body, Theme::dark());
        assert_eq!(spans.iter().map(|span| span.content.as_ref()).collect::<String>(), body);
        assert_eq!(spans.iter().filter_map(|span| span.link.as_deref()).collect::<Vec<_>>(), [
            "https://example.org/valid"
        ]);
        let prefix = "https://example.org/";
        let at_limit = format!("{prefix}{}", "a".repeat(512 - prefix.len()));
        assert_eq!(
            super::spans(&at_limit, Theme::dark())[0].link.as_deref(),
            Some(at_limit.as_str())
        );
    }

    #[test]
    fn wrapped_cells_retain_the_same_complete_native_hyperlink() {
        let app = TestApp::with_hyperlinks(18, 6);
        let url = "https://example.org/long/path?with=a_query&more=1";
        let text = Text::new(&app, spans(url, app.theme())).width(18).wrap(WrapMode::Char);
        app.root().add(&text);
        let frame = app.render();
        assert!(
            frame.row(1).chars().any(|c| !c.is_whitespace()),
            "URL must wrap onto a second line"
        );
        let session = app.session();
        let first = session.link_id(0, 0).unwrap().expect("first URL line is linked");
        let second = session.link_id(0, 1).unwrap().expect("wrapped URL line is linked");
        assert_eq!(first, second);
        assert_eq!(session.context().link_url(first).unwrap(), url);
        assert_eq!(session.context().link_url(second).unwrap(), url);
    }
}
