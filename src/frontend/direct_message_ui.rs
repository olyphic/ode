//! Explicit Matrix user-ID direct message flow, with correlated completion ownership.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pending: Option<(u64, u64)>,
    feedback: Option<String>,
}

impl ClientUi {
    pub(super) fn render_direct_message(&self, app: &App) {
        let (busy, feedback) = {
            let model = self.model.borrow();
            (model.direct_message.pending.is_some(), model.direct_message.feedback.clone())
        };
        self.dialog_actions.borrow_mut().clear();
        self.dialog_controls.borrow_mut().clear();
        self.dialog_controls.borrow_mut().push(self.modal_input.as_any());
        self.modal_body.clear().content_padding(0).content_gap(1);
        if let Some(feedback) = feedback {
            self.modal_body.add(
                &Text::new(app, feedback)
                    .fg(if busy {
                        app.theme().muted
                    } else {
                        app.theme().error
                    })
                    .wrap(WrapMode::Word),
            );
        }
        self.modal_body.add(&Text::new(app,
            "Enter a full Matrix user ID. An existing direct message opens; otherwise a new encrypted conversation invites this user.")
            .fg(app.theme().muted).wrap(WrapMode::Word));
        self.modal_body.scroll_to(0.0, 0.0);
        self.modal_buttons.clear();
        self.modal_buttons.add(&self.dialog_button(app, "Close · Esc", {
            let ui = self.clone();
            move |cx| ui.close_dialog(cx)
        }));
        let open = self.dialog_primary(
            app,
            if busy {
                "Opening…"
            } else {
                "Open conversation"
            },
            {
                let ui = self.clone();
                move |cx| ui.submit_direct_message(cx)
            },
        );
        components::set_action_enabled(app, &open, ActionRole::Primary, !busy);
        self.modal_buttons.add(&open);
        self.compact_dialog_footer(app, Some(Dialog::DirectMessage), app.size().0);
    }

    pub(super) fn submit_direct_message(&self, app: &App) {
        {
            let model = self.model.borrow();
            if model.dialog != Some(Dialog::DirectMessage) || model.direct_message.pending.is_some()
            {
                return;
            }
        }
        let user = match crate::backend::direct_messages::validate_user(&self.modal_input.value()) {
            Ok(user) => user.to_string(),
            Err(error) => {
                self.model.borrow_mut().direct_message.feedback = Some(error);
                self.render_direct_message(app);
                return;
            },
        };
        let request = {
            let mut model = self.model.borrow_mut();
            let request = model.next_nonce;
            model.next_nonce += 1;
            model.direct_message.pending = Some((request, model.dialog_epoch));
            model.direct_message.feedback = Some(format!("Opening {user}…"));
            request
        };
        self.render_direct_message(app);
        self.emit(app, Intent::StartDirectMessage { user, request });
    }

    pub(super) fn direct_message_opened(
        &self,
        app: &App,
        request: u64,
        result: Result<String, String>,
    ) {
        {
            let mut model = self.model.borrow_mut();
            if model.dialog != Some(Dialog::DirectMessage) ||
                model.direct_message.pending != Some((request, model.dialog_epoch))
            {
                return;
            }
            model.direct_message.pending = None;
        }
        match result {
            Ok(room) => {
                self.close_dialog(app);
                self.select_view(app, ViewKey { room, thread: None });
                self.set_status("Direct message opened");
            },
            Err(error) => {
                self.model.borrow_mut().direct_message.feedback = Some(error);
                self.render_direct_message(app);
            },
        }
    }
}
