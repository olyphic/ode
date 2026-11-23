//! Bounded owned HTML preparation and terminal projection. No DOM leaves this module.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use matrix_sdk::ruma::events::room::message::{FormattedBody, MessageType, Relation};
use ruma_html::{Html, NodeRef};
use sha2::{Digest, Sha256};

use super::rich_text::{
    FORMATTED_FALLBACK,
    RichBody,
    RichRun,
    RichStyle,
    allowed_link,
    source_revision,
};
use crate::message::MessageEvent;

pub(crate) const MAX_INPUT: usize = 64 * 1024;
pub(crate) const MAX_BATCH: usize = 1024 * 1024;
const MAX_NODES: usize = 4096;
const MAX_DEPTH: usize = 64;
const MAX_RUNS: usize = 2048;
const MAX_OUTPUT: usize = 64 * 1024;
const MAX_CACHE: usize = 512;
const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;

// Deliberately no Debug: even temporary metadata may include concealed content.
pub(crate) enum Source {
    Html {
        plain: String,
        html: String,
        strip_reply: bool,
        descriptor: Option<String>,
    },
    Rejected,
}

pub(crate) fn reply_fallback(event: &MessageEvent) -> bool {
    let relation = match event {
        MessageEvent::Original(event, _) => event.content.relates_to.as_ref(),
        MessageEvent::Local(_, _, event) => event.relates_to.as_ref(),
        _ => None,
    };
    matches!(relation, Some(Relation::Reply(_))) ||
        matches!(relation, Some(Relation::Thread(thread)) if thread.in_reply_to.is_some())
}

pub(crate) fn spoiler_hint(kind: &MessageType) -> bool {
    let html = match kind {
        MessageType::Text(value) => value.formatted.as_ref(),
        MessageType::Notice(value) => value.formatted.as_ref(),
        MessageType::Emote(value) => value.formatted.as_ref(),
        MessageType::Image(value) => value.formatted_caption(),
        MessageType::File(value) => value.formatted_caption(),
        MessageType::Audio(value) => value.formatted_caption(),
        MessageType::Video(value) => value.formatted_caption(),
        MessageType::Gallery(value) => value.formatted.as_ref(),
        MessageType::_Custom(_) => {
            return kind
                .data()
                .get("formatted_body")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|html| {
                    html.len() <= MAX_INPUT && html.to_ascii_lowercase().contains("data-mx-spoiler")
                });
        },
        _ => None,
    };
    html.is_some_and(|value| {
        value.body.len() <= MAX_INPUT && value.body.to_ascii_lowercase().contains("data-mx-spoiler")
    })
}

pub(crate) fn source(event: &MessageEvent, remaining: &mut usize) -> Option<Source> {
    capture(event.msgtype()?, reply_fallback(event), remaining)
}

/// Borrow typed metadata directly. Custom data() borrows its extension map; never serialize the
/// full message/gallery or copy unrelated extension fields under the application store lock.
pub(crate) fn capture(
    msgtype: &MessageType,
    strip_reply: bool,
    remaining: &mut usize,
) -> Option<Source> {
    let formatted: Option<&FormattedBody> = match msgtype {
        MessageType::Text(value) => value.formatted.as_ref(),
        MessageType::Notice(value) => value.formatted.as_ref(),
        MessageType::Emote(value) => value.formatted.as_ref(),
        MessageType::Image(value) => value.formatted_caption(),
        MessageType::File(value) => value.formatted_caption(),
        MessageType::Audio(value) => value.formatted_caption(),
        MessageType::Video(value) => value.formatted_caption(),
        MessageType::Gallery(value) => value.formatted.as_ref(),
        MessageType::_Custom(_) => {
            let data = msgtype.data();
            let format = data.get("format");
            let html = data.get("formatted_body");
            if format.is_none() && html.is_none() {
                return None;
            }
            return Some(
                match (
                    format.and_then(serde_json::Value::as_str),
                    html.and_then(serde_json::Value::as_str),
                ) {
                    (Some("org.matrix.custom.html"), Some(html)) => {
                        owned(msgtype.body(), html, strip_reply, remaining, None)
                    },
                    _ => Source::Rejected,
                },
            );
        },
        _ => None,
    };
    let formatted = formatted?;
    let descriptor = match msgtype {
        MessageType::Image(value) => Some(("Image", value.filename())),
        MessageType::File(value) => Some(("File", value.filename())),
        MessageType::Audio(value) => Some(("Audio", value.filename())),
        MessageType::Video(value) => Some(("Video", value.filename())),
        _ => None,
    };
    if descriptor.is_some_and(|(_, filename)| filename.len() > MAX_INPUT) {
        return Some(Source::Rejected);
    }
    let descriptor = descriptor.map(|(kind, filename)| format!("[{kind}: {filename}]"));
    Some(if formatted.format.as_str() == "org.matrix.custom.html" {
        owned(msgtype.body(), &formatted.body, strip_reply, remaining, descriptor)
    } else {
        Source::Rejected
    })
}

fn owned(
    plain: &str,
    html: &str,
    strip_reply: bool,
    remaining: &mut usize,
    descriptor: Option<String>,
) -> Source {
    let bytes = plain
        .len()
        .saturating_add(html.len())
        .saturating_add(descriptor.as_ref().map_or(0, String::len));
    if bytes > MAX_INPUT ||
        bytes > *remaining ||
        html.bytes().filter(|byte| *byte == b'<').count() > MAX_NODES
    {
        return Source::Rejected;
    }
    *remaining -= bytes;
    Source::Html {
        plain: plain.into(),
        html: html.into(),
        strip_reply,
        descriptor,
    }
}

/// One synchronous helper for quotes and notification display, always concealed.
pub(crate) fn concealed(source: Source) -> String {
    Cache::default()
        .format(source)
        .map_or_else(|| FORMATTED_FALLBACK.into(), |body| body.visible(false).text)
}

#[derive(Default)]
pub(crate) struct Cache {
    view: Option<super::model::ViewKey>,
    entries: HashMap<[u8; 32], Arc<RichBody>>,
    lru: VecDeque<[u8; 32]>,
    bytes: usize,
}
impl Cache {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.bytes = 0;
    }
    pub(crate) fn select(&mut self, view: Option<&super::model::ViewKey>) {
        if self.view.as_ref() != view {
            self.clear();
            self.view = view.cloned();
        }
    }
    pub(crate) fn format(&mut self, source: Source) -> Option<Arc<RichBody>> {
        let Source::Html { plain, html, strip_reply, descriptor } = source else {
            return None;
        };
        let mut revision =
            source_revision(&plain, Some("org.matrix.custom.html"), Some(&html), strip_reply);
        if let Some(descriptor) = &descriptor {
            let mut digest = Sha256::new();
            digest.update(b"ode-rich-media-context-1\0");
            digest.update(revision);
            digest.update((descriptor.len() as u64).to_le_bytes());
            digest.update(descriptor.as_bytes());
            revision = digest.finalize().into();
        }
        if let Some(body) = self.entries.get(&revision).cloned() {
            self.lru.retain(|key| key != &revision);
            self.lru.push_back(revision);
            return Some(body);
        }
        let mut body = parse(&html, strip_reply, revision)?;
        if let Some(descriptor) = descriptor {
            let text = format!("\n{}", clean_text(&descriptor));
            if body.runs.len() >= MAX_RUNS ||
                body.runs.iter().map(|run| run.text.len()).sum::<usize>() + text.len() >
                    MAX_OUTPUT
            {
                return None;
            }
            body.runs.push(RichRun { text, ..Default::default() });
        }
        let body = Arc::new(body);
        let bytes = accounted(&body);
        if bytes <= MAX_CACHE_BYTES {
            while self.entries.len() >= MAX_CACHE || self.bytes + bytes > MAX_CACHE_BYTES {
                let Some(oldest) = self.lru.pop_front() else {
                    break;
                };
                if let Some(old) = self.entries.remove(&oldest) {
                    self.bytes -= accounted(&old);
                }
            }
            self.bytes += bytes;
            self.entries.insert(revision, body.clone());
            self.lru.push_back(revision);
        }
        Some(body)
    }
    /// Only the current prepared projection survives. Edits/redactions/window changes cannot
    /// leave an old off-window spoiler payload in this account's formatting cache.
    pub(crate) fn retain(&mut self, revisions: &HashSet<[u8; 32]>) {
        self.entries.retain(|revision, _| revisions.contains(revision));
        self.lru.retain(|revision| revisions.contains(revision));
        self.bytes = self.entries.values().map(|body| accounted(body)).sum();
    }
}
fn accounted(body: &RichBody) -> usize {
    32 + body
        .runs
        .iter()
        .map(|run| run.text.len() + run.href.as_ref().map_or(0, String::len))
        .sum::<usize>()
}

/// Holding every original node prevents recursive Rc destruction, including rejected subtrees.
/// Public children() returns owned handles. Retain all nodes before any semantic early return.
struct FlatDom {
    html: Option<Html>,
    nodes: Vec<NodeRef>,
    valid: bool,
}
impl FlatDom {
    fn new(html: Html) -> Self {
        let nodes = html.children().collect::<Vec<_>>();
        let mut dom = Self { html: Some(html), nodes, valid: true };
        let mut depths = vec![1usize; dom.nodes.len()];
        let mut cursor = 0;
        while cursor < dom.nodes.len() {
            let depth = depths[cursor];
            let children = dom.nodes[cursor].children().collect::<Vec<_>>();
            depths.extend(std::iter::repeat_n(depth + 1, children.len()));
            dom.nodes.extend(children);
            if depth > MAX_DEPTH || dom.nodes.len() > MAX_NODES {
                dom.valid = false;
            }
            cursor += 1;
        }
        dom
    }
}
impl Drop for FlatDom {
    fn drop(&mut self) {
        drop(self.html.take());
        // drain consumes parent-before-child; every descendant still has its later flat handle.
        for node in self.nodes.drain(..) {
            drop(node);
        }
    }
}

#[derive(Clone, Default)]
struct Context {
    style: RichStyle,
    href: Option<String>,
    anchored: bool,
    spoiler: bool,
    pre: bool,
    quote: usize,
    list: usize,
    marker: Option<String>,
}
struct Writer {
    runs: Vec<RichRun>,
    bytes: usize,
    space: bool,
}
impl Writer {
    fn push(&mut self, text: &str, context: &Context) -> Option<()> {
        if text.is_empty() {
            return Some(());
        }
        self.bytes = self.bytes.checked_add(text.len())?;
        if self.bytes > MAX_OUTPUT {
            return None;
        }
        let clean = clean_text(text);
        let append = |runs: &mut Vec<RichRun>, text: &str, href: Option<String>| {
            if text.is_empty() {
                return;
            }
            if let Some(last) = runs.last_mut() &&
                last.style == context.style &&
                last.href == href &&
                last.spoiler == context.spoiler
            {
                last.text.push_str(text);
            } else {
                runs.push(RichRun {
                    text: text.into(),
                    style: context.style,
                    href,
                    spoiler: context.spoiler,
                });
            }
        };
        if context.anchored || context.style.code {
            append(&mut self.runs, &clean, context.href.clone());
        } else {
            let mut cursor = 0;
            for link in linkify::LinkFinder::new()
                .links(&clean)
                .filter(|link| allowed_link(link.as_str()))
            {
                append(&mut self.runs, &clean[cursor..link.start()], None);
                append(&mut self.runs, link.as_str(), Some(link.as_str().into()));
                cursor = link.end();
            }
            if cursor < clean.len() {
                append(&mut self.runs, &clean[cursor..], None);
            }
        }
        if self.runs.len() > MAX_RUNS {
            return None;
        }
        Some(())
    }
    fn text(&mut self, text: &str, context: &Context) -> Option<()> {
        if context.pre {
            self.space = false;
            return self.push(text, context);
        }
        let mut normalized = String::new();
        for ch in text.chars() {
            if ch.is_whitespace() {
                self.space = true;
            } else {
                if self.space &&
                    (!normalized.is_empty() ||
                        self.runs.last().is_some_and(|run| {
                            !run.text.ends_with('\n') || (run.spoiler && !context.spoiler)
                        }))
                {
                    if normalized.is_empty() {
                        // A separator across DOM/style/spoiler boundaries is not the next
                        // node's secret text or hyperlink. Hide it only between two secrets.
                        let spoiler =
                            self.runs.last().is_some_and(|run| run.spoiler) && context.spoiler;
                        self.push(" ", &Context { spoiler, ..Default::default() })?;
                    } else {
                        normalized.push(' ');
                    }
                }
                self.space = false;
                normalized.push(ch);
            }
        }
        self.push(&normalized, context)
    }
    fn newline(&mut self, count: usize, spoiler: bool) -> Option<()> {
        self.space = false;
        if self.runs.is_empty() {
            return Some(());
        }
        let existing = self
            .runs
            .iter()
            .rev()
            .flat_map(|run| run.text.chars().rev())
            .take_while(|ch| *ch == '\n')
            .count();
        if existing < count {
            self.push(&"\n".repeat(count - existing), &Context { spoiler, ..Default::default() })?;
        }
        Some(())
    }
}

fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .filter(|ch| !matches!(*ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

fn parse(html: &str, strip_reply: bool, revision: [u8; 32]) -> Option<RichBody> {
    // html5ever recovery logs may quote remote input. This synchronous scope never spans await.
    let html =
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            Html::parse(html)
        });
    let dom = FlatDom::new(html);
    if !dom.valid {
        return None;
    }
    let mut writer = Writer { runs: Vec::new(), bytes: 0, space: false };
    enum Task {
        Enter(NodeRef, Context),
        Break(usize, bool),
    }
    let mut tasks: Vec<_> = dom
        .html
        .as_ref()?
        .children()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|node| Task::Enter(node, Context::default()))
        .collect();
    while let Some(task) = tasks.pop() {
        let Task::Enter(node, mut context) = task else {
            let Task::Break(count, spoiler) = task else {
                unreachable!()
            };
            writer.newline(count, spoiler)?;
            continue;
        };
        if let Some(text) = node.as_text() {
            writer.text(&text.borrow(), &context)?;
            continue;
        }
        let Some(element) = node.as_element() else {
            continue;
        };
        let name = element.name.local.as_ref();
        let attrs = element.attrs.borrow();
        let attr = |key: &str| {
            attrs
                .iter()
                .find(|attr| attr.name.local.as_ref() == key)
                .map(|attr| attr.value.as_ref())
        };
        if matches!(name, "script" | "style" | "template" | "iframe" | "object") ||
            (name == "mx-reply" && strip_reply)
        {
            continue;
        }
        context.spoiler |= attr("data-mx-spoiler").is_some();
        if name == "math" || attr("data-mx-maths").is_some() {
            writer.text("[Math]", &context)?;
            continue;
        }
        if name == "table" {
            writer.text("[Table]", &context)?;
            continue;
        }
        if name == "img" {
            let alt = attr("alt").filter(|alt| alt.len() <= 256);
            writer.text(
                &alt.map_or_else(|| "[Image]".into(), |alt| format!("[Image: {alt}]")),
                &context,
            )?;
            continue;
        }
        let breaks = match name {
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => 2,
            "div" | "pre" | "blockquote" | "ul" | "ol" | "li" => 1,
            _ => 0,
        };
        if breaks > 0 {
            writer.newline(breaks, context.spoiler)?;
            tasks.push(Task::Break(breaks, context.spoiler));
        }
        match name {
            "b" | "strong" => context.style.bold = true,
            "i" | "em" => context.style.italic = true,
            "u" => context.style.underline = true,
            "s" | "strike" | "del" => context.style.strike = true,
            "code" | "pre" => {
                context.style.code = true;
                context.pre = true;
            },
            "a" => {
                context.anchored = true;
                context.href = attr("href").filter(|href| allowed_link(href)).map(str::to_owned);
            },
            "blockquote" => {
                context.quote += 1;
                writer.push(&"> ".repeat(context.quote), &context)?;
            },
            "ul" | "ol" => context.list += 1,
            "li" => {
                writer.push(
                    &format!(
                        "{}{}",
                        "  ".repeat(context.list.saturating_sub(1)),
                        context.marker.as_deref().unwrap_or("• ")
                    ),
                    &context,
                )?;
            },
            "br" => {
                writer.newline(1, context.spoiler)?;
                continue;
            },
            "hr" => {
                writer.newline(1, context.spoiler)?;
                writer.push("—", &context)?;
                writer.newline(1, context.spoiler)?;
                continue;
            },
            _ => {},
        }
        let children = node.children().collect::<Vec<_>>();
        let mut index = attr("start").and_then(|value| value.parse::<u32>().ok()).unwrap_or(1);
        let mut child_tasks = Vec::new();
        for child in children {
            let mut child_context = context.clone();
            if matches!(name, "ul" | "ol") &&
                child
                    .as_element()
                    .is_some_and(|element| element.name.local.as_ref() == "li")
            {
                child_context.marker = Some(if name == "ol" {
                    format!("{index}. ")
                } else {
                    "• ".into()
                });
                index = index.saturating_add(1);
            }
            child_tasks.push(Task::Enter(child, child_context));
        }
        tasks.extend(child_tasks.into_iter().rev());
    }
    while writer
        .runs
        .last()
        .is_some_and(|run| !run.style.code && run.text.ends_with('\n'))
    {
        let run = writer.runs.last_mut()?;
        while run.text.ends_with('\n') {
            run.text.pop();
        }
        if run.text.is_empty() {
            writer.runs.pop();
        }
    }
    Some(RichBody { revision, runs: writer.runs })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn budget() -> usize {
        MAX_BATCH
    }
    fn input(html: &str) -> Source {
        let mut remaining = MAX_BATCH;
        owned("Plain fallback", html, false, &mut remaining, None)
    }
    fn rich(html: &str) -> Arc<RichBody> {
        Cache::default().format(input(html)).expect("valid bounded HTML")
    }
    fn msgtype(content: Value) -> MessageType {
        serde_json::from_value::<crate::prelude::RoomMessageEventContent>(content)
            .unwrap()
            .msgtype
    }
    fn event(content: Value) -> MessageEvent {
        let event: crate::prelude::OriginalRoomMessageEvent = serde_json::from_value(json!({"type":"m.room.message","event_id":"$formatted","room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":content})).unwrap();
        crate::message::Message::from(event).event
    }

    #[test]
    fn explicit_metadata_only_preserves_literal_plain_bodies_and_rejects_missing_custom_fields() {
        let plain = event(json!({"msgtype":"m.text","body":"**literal** <b>literal</b>"}));
        assert!(source(&plain, &mut budget()).is_none());
        for metadata in [
            json!({"format":"org.matrix.custom.html"}),
            json!({"formatted_body":"hidden"}),
            json!({"format":{},"formatted_body":"hidden"}),
            json!({"format":"org.matrix.custom.html","formatted_body":[]}),
            json!({"format":"unknown","formatted_body":"hidden"}),
        ] {
            let mut content = json!({"msgtype":"com.example.custom","body":"PRIVATE"});
            content
                .as_object_mut()
                .unwrap()
                .extend(metadata.as_object().unwrap().clone());
            let source = source(&event(content), &mut budget()).unwrap();
            assert_eq!(concealed(source), FORMATTED_FALLBACK);
        }
    }

    #[test]
    fn html_entities_styles_code_lists_quotes_and_recovery_become_owned_runs() {
        let body = rich(
            "<p>A &amp; <b>bold <i>both</i></b> <u>under</u><del>gone</del></p><blockquote>quoted</blockquote><ol start='3'><li>three</li><li>four</li></ol><pre><code> a\n\t好  b</code></pre><p><em>unclosed",
        );
        let visible = body.visible(false);
        assert!(visible.text.contains("A & bold both undergone"));
        assert!(visible.text.contains("> quoted"));
        assert!(visible.text.contains("3. three\n4. four"));
        assert!(visible.text.contains(" a\n\t好  b"));
        assert!(
            visible
                .runs
                .iter()
                .any(|run| run.text == "both" && run.style.bold && run.style.italic)
        );
        assert!(visible.runs.iter().any(|run| run.style.underline));
        assert!(visible.runs.iter().any(|run| run.style.strike));
        assert!(visible.runs.iter().any(|run| run.style.code));
        assert!(visible.text.ends_with("unclosed"));
    }

    #[test]
    fn actual_href_is_preserved_and_rejected_anchor_labels_are_not_relinked() {
        let body = rich(
            "<a href='https://actual.example/a?x=1&amp;y=2'>different label</a> <a href='javascript:alert(1)'>https://label.example/blocked</a> <a>https://label.example/missing</a> https://bare.example/ok",
        );
        let visible = body.visible(false);
        assert_eq!(visible.links, [
            "https://actual.example/a?x=1&y=2",
            "https://bare.example/ok"
        ]);
        assert!(visible.text.contains("different label"));
        assert!(visible.text.contains("https://label.example/blocked"));
        assert!(!visible.links.iter().any(|href| href.contains("label.example")));
        for url in [
            "file:///tmp/private",
            "mxc://example/private",
            "https://example/a&#10;b",
            "https://example/a b",
        ] {
            assert!(
                rich(&format!("<a href='{url}'>https://fake.example</a>"))
                    .visible(false)
                    .links
                    .is_empty()
            );
        }
    }

    #[test]
    fn spoiler_descendants_styles_links_and_block_breaks_stay_concealed_together() {
        let body = rich(
            "Public <span data-mx-spoiler><b>PRIVATE</b><a href='https://private.example/secret'>hidden</a><p>also hidden</p></span> end",
        );
        let concealed = body.visible(false);
        assert_eq!(concealed.text, "Public [Spoiler] end");
        assert_eq!(concealed.text.matches("[Spoiler]").count(), 1);
        assert!(!concealed.text.contains("PRIVATE"));
        assert!(concealed.links.is_empty());
        let revealed = body.visible(true);
        assert!(revealed.text.contains("PRIVATE"));
        assert_eq!(revealed.links, ["https://private.example/secret"]);
        assert!(!format!("{body:?}").contains("PRIVATE"));
    }

    #[test]
    fn unsafe_contents_math_tables_images_and_controls_have_explicit_safe_results() {
        let body = rich(
            "<script>PRIVATE_SCRIPT</script><style>PRIVATE_STYLE</style><iframe>PRIVATE_FRAME</iframe><object>PRIVATE_OBJECT</object><template>PRIVATE_TEMPLATE</template><unknown>safe</unknown><span data-mx-maths='x'>math fallback</span><table><tr><td>PRIVATE_TABLE</td></tr></table><img src='mxc://private' alt='caption'/>\u{1b}tail",
        );
        let visible = body.visible(false);
        assert!(!visible.text.contains("PRIVATE_"));
        assert!(!visible.text.contains('\u{1b}'));
        assert!(visible.text.contains("safe[Math][Table][Image: caption]tail"));
        assert!(visible.links.is_empty());
    }

    #[test]
    fn rich_reply_fallback_is_removed_only_for_genuine_reply_relations() {
        let content = |relation: Value| json!({"msgtype":"m.text","body":"> <@old:example.org> ancestor\n\nOwn quote","format":"org.matrix.custom.html","formatted_body":"<mx-reply>ancestor</mx-reply><blockquote>Own quote</blockquote>","m.relates_to":relation});
        let reply = event(content(json!({"m.in_reply_to":{"event_id":"$old"}})));
        let text = concealed(source(&reply, &mut budget()).unwrap());
        assert!(!text.contains("ancestor"));
        assert!(text.contains("> Own quote"));
        let ordinary = event(content(json!({"rel_type":"com.example.unknown","event_id":"$old"})));
        assert!(concealed(source(&ordinary, &mut budget()).unwrap()).contains("ancestor"));
        for fallback in [false, true] {
            let threaded = event(content(
                json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":fallback,"m.in_reply_to":{"event_id":"$old"}}),
            ));
            assert!(!concealed(source(&threaded, &mut budget()).unwrap()).contains("ancestor"));
        }
    }

    #[test]
    fn typed_media_caption_retains_filename_and_filename_edits_change_revision() {
        let content = |filename: Option<&str>| {
            let mut content = json!({"msgtype":"m.file","body":"Readable caption","format":"org.matrix.custom.html","formatted_body":"<b>Rich caption</b>","url":"mxc://example/file"});
            if let Some(filename) = filename {
                content["filename"] = filename.into();
            }
            msgtype(content)
        };
        let mut cache = Cache::default();
        let first = cache
            .format(capture(&content(Some("report.txt")), false, &mut budget()).unwrap())
            .unwrap();
        assert_eq!(first.visible(false).text, "Rich caption\n[File: report.txt]");
        let second = cache
            .format(capture(&content(Some("renamed.txt")), false, &mut budget()).unwrap())
            .unwrap();
        assert_ne!(first.revision, second.revision);
        for filename in [None, Some("Readable caption")] {
            assert!(
                capture(&content(filename), false, &mut budget()).is_none(),
                "filename-only media must keep legacy literal descriptor"
            );
        }
    }

    #[test]
    fn deep_wide_entity_and_output_budgets_reject_safely_without_recursive_teardown() {
        let deep = format!("{}hidden{}", "<div>".repeat(2000), "</div>".repeat(2000));
        // 4000 raw '<' bytes is admitted, then depth rejection must safely release all nodes.
        assert!(Cache::default().format(input(&deep)).is_none());
        assert!(matches!(input(&"<br>".repeat(4097)), Source::Rejected));
        let many_runs = "<b>x</b>y".repeat(1025);
        assert!(Cache::default().format(input(&many_runs)).is_none());
        let output =
            format!("{}{}{}", "<ul>".repeat(60), "<li>x</li>".repeat(600), "</ul>".repeat(60));
        assert!(Cache::default().format(input(&output)).is_none());
        let entities = rich(&"&amp;".repeat(2000));
        assert_eq!(entities.visible(false).text, "&".repeat(2000));
        assert!(matches!(input(&"x".repeat(MAX_INPUT)), Source::Rejected));
        let mut remaining = 5;
        assert!(matches!(owned("plain", "html", false, &mut remaining, None), Source::Rejected));
        assert_eq!(remaining, 5);
    }

    #[test]
    fn cache_reuses_content_revisions_and_evicts_removed_or_revised_payloads() {
        let mut cache = Cache::default();
        let first = cache.format(input("<b>same</b>")).unwrap();
        assert!(Arc::ptr_eq(&first, &cache.format(input("<b>same</b>")).unwrap()));
        for index in 0..MAX_CACHE + 5 {
            cache.format(input(&format!("<p>{index}</p>"))).unwrap();
        }
        assert!(cache.entries.len() <= MAX_CACHE);
        assert!(cache.bytes <= MAX_CACHE_BYTES);
        assert!(!cache.entries.contains_key(&first.revision));
        let latest = cache.format(input("<a href='https://changed.example'>same</a>")).unwrap();
        assert_ne!(latest.revision, first.revision);
        cache.retain(&HashSet::from([latest.revision]));
        assert_eq!(cache.entries.len(), 1);
        cache.retain(&HashSet::new());
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }
    #[test]
    fn cache_releases_payload_arcs_after_redaction_eviction_and_view_changes() {
        let mut cache = Cache::default();
        let view = super::super::model::ViewKey { room: "!room:example.org".into(), thread: None };
        cache.select(Some(&view));
        let body = cache
            .format(input("<span data-mx-spoiler>PRIVATE_RETAINED</span>"))
            .unwrap();
        let weak = Arc::downgrade(&body);
        drop(body);
        cache.retain(&HashSet::new());
        assert!(weak.upgrade().is_none(), "redacted/evicted sources must not stay in LRU");
        let body = cache.format(input("<span data-mx-spoiler>PRIVATE_VIEW</span>")).unwrap();
        let weak = Arc::downgrade(&body);
        drop(body);
        cache.select(Some(&super::super::model::ViewKey {
            room: "!other:example.org".into(),
            thread: None,
        }));
        assert!(
            weak.upgrade().is_none(),
            "scope changes retire old plaintext even at the same revision"
        );
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn code_preserves_leading_tabs_and_trailing_newlines() {
        assert_eq!(
            rich("<pre><code> a\n\t好  b\n</code></pre>").visible(false).text,
            " a\n\t好  b\n"
        );
    }
}
