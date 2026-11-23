//! Local spoiler grants and one visible projection for every message consumer.
use super::*;
use crate::backend::rich_text::VisibleBody;

#[derive(Default)]
pub(super) struct State {
    pub(super) grants: HashMap<message_interaction::Target, [u8; 32]>,
    pub(super) menu_revision: Option<[u8; 32]>,
    pub(super) palette_revision: Option<[u8; 32]>,
}

pub(super) fn spans(body: VisibleBody, theme: Theme) -> Vec<Span<'static>> {
    body.runs
        .into_iter()
        .map(|run| {
            let mut style = Style::new();
            if run.style.bold {
                style = style.bold();
            }
            if run.style.italic {
                style = style.italic();
            }
            if run.style.underline {
                style = style.underline();
            }
            if run.style.strike {
                style = style.strikethrough();
            }
            if run.style.code {
                style = style.bg(theme.surface);
            }
            let mut span = Span::styled(run.text, style);
            if let Some(href) = run.href {
                span = span.fg(theme.accent).underline().link(href);
            }
            span
        })
        .collect()
}

impl ClientUi {
    pub(super) fn spoilers_revealed(&self, message: &MessageItem) -> bool {
        let Some(rich) = &message.rich_body else {
            return false;
        };
        let view = self.model.borrow().view.clone();
        view.as_ref()
            .and_then(|view| message_interaction::Target::new(view, message))
            .is_some_and(|target| {
                self.rich_messages.borrow().grants.get(&target) == Some(&rich.revision)
            })
    }

    pub(super) fn visible_message(&self, message: &MessageItem) -> VisibleBody {
        if let Some(rich) = &message.rich_body {
            rich.visible(self.spoilers_revealed(message))
        } else {
            let text = message.inspection_body.as_deref().unwrap_or(&message.body).to_owned();
            VisibleBody {
                text: text.clone(),
                links: super::super::links::destinations(&text),
                ..Default::default()
            }
        }
    }

    pub(super) fn message_spans(&self, message: &MessageItem, theme: Theme) -> Vec<Span<'static>> {
        if message.rich_body.is_some() {
            spans(self.visible_message(message), theme)
        } else {
            super::super::links::spans(&self.visible_message(message).text, theme)
        }
    }

    pub(super) fn reconcile_rich_messages(&self, app: &App, snapshot: &Snapshot) {
        let before = self.rich_messages.borrow().grants.len();
        self.rich_messages.borrow_mut().grants.retain(|target, revision| {
            target.resolve(snapshot.view.as_ref(), &snapshot.messages).is_some_and(
                |(_, message)| {
                    message
                        .rich_body
                        .as_ref()
                        .is_some_and(|rich| rich.revision == *revision && rich.has_spoilers())
                },
            )
        });
        if self.rich_messages.borrow().grants.len() != before {
            app.clear_selection();
        }
    }

    pub(super) fn toggle_spoilers(
        &self,
        app: &App,
        target: &message_interaction::Target,
        expected: [u8; 32],
    ) {
        let Some((_, message)) = self.resolve_message_target(target) else {
            return;
        };
        let Some(rich) = message
            .rich_body
            .as_ref()
            .filter(|rich| rich.revision == expected && rich.has_spoilers())
        else {
            return;
        };
        let focus = self.invoking_message_target(app);
        let offset = focus
            .as_ref()
            .and_then(|target| {
                self.message_cards.borrow().get(target).and_then(WeakWidget::upgrade)
            })
            .map(|card| card.rect().screen_y);
        let revealed = self.spoilers_revealed(&message);
        if revealed {
            app.clear_selection();
        }
        if revealed {
            self.rich_messages.borrow_mut().grants.remove(target);
        } else {
            self.rich_messages
                .borrow_mut()
                .grants
                .insert(target.clone(), rich.revision);
        }
        self.render_timeline(app);
        self.refresh_message_details(app);
        if self.model.borrow().read_by_target.is_some() {
            self.render_read_by(app);
        }
        self.render_message_find(app);
        self.clear_hidden_message_surfaces();
        if let Some(focus) = focus {
            self.focus_message_target(app, &focus);
            if let (Some(offset), Some(card)) =
                (offset, self.message_cards.borrow().get(&focus).and_then(WeakWidget::upgrade))
            {
                let ui = self.clone();
                let once = Cell::new(true);
                let card_ref = card.downgrade();
                card.on_resize(move |cx, _| {
                    if once.replace(false) &&
                        ui.focused_message_target(cx).as_ref() == Some(&focus) &&
                        let Some(card) = card_ref.upgrade()
                    {
                        let delta = card.rect().screen_y - offset;
                        ui.timeline.scroll_by(0.0, delta);
                    }
                });
            }
        }
    }

    pub(super) fn add_spoiler_control(
        &self,
        app: &App,
        card: &View,
        view: Option<&ViewKey>,
        message: &MessageItem,
    ) {
        let Some(rich) = message.rich_body.as_ref().filter(|rich| rich.has_spoilers()) else {
            return;
        };
        let Some(target) = view.and_then(|view| message_interaction::Target::new(view, message))
        else {
            return;
        };
        let revision = rich.revision;
        let was_revealed = self.spoilers_revealed(message);
        let ui = self.clone();
        card.add(&components::action_text(
            app,
            if self.spoilers_revealed(message) {
                "Hide spoilers"
            } else {
                "Reveal spoilers"
            },
            ActionRole::Secondary,
            move |cx| {
                if ui
                    .resolve_message_target(&target)
                    .is_some_and(|(_, message)| ui.spoilers_revealed(&message) == was_revealed)
                {
                    ui.toggle_spoilers(cx, &target, revision);
                }
            },
        ));
    }
}
