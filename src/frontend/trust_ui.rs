//! Persistent account/identity context and permission-aware composition.
use super::*;

impl ClientUi {
    pub(super) fn compose_problem(&self) -> Option<String> {
        let model = self.model.borrow();
        if model.connection_status == ConnectionStatus::SessionExpired {
            Some("Your session expired. Sign in again to send.".into())
        } else {
            model.compose_permission.reason().map(str::to_owned)
        }
    }

    pub(super) fn render_safety(&self, app: &App) {
        let problem = self.compose_problem();
        let label = {
            let model = self.model.borrow();
            if model.connection_status == ConnectionStatus::SessionExpired {
                Some("Session expired · Sign in".to_owned())
            } else if model.trust_warnings.len() > 1 {
                Some(format!("{} identities changed · Verify", model.trust_warnings.len()))
            } else {
                model.trust_warnings.first().map(|warning| {
                    if warning.own {
                        "Your signing identity changed · Verify".into()
                    } else {
                        let name = if warning.display_name.trim().is_empty() {
                            &warning.user_id
                        } else {
                            &warning.display_name
                        };
                        format!("{name}’s identity changed · Verify")
                    }
                })
            }
        };
        let shown = label.is_some();
        self.safety_notice.set_text(label.unwrap_or_default()).visible(shown);
        components::set_action_enabled(app, &self.safety_notice, ActionRole::Destructive, shown);
        components::set_action_enabled(
            app,
            &self.compose_attach,
            ActionRole::Secondary,
            problem.is_none(),
        );
        components::set_action_enabled(
            app,
            &self.compose_send,
            ActionRole::Secondary,
            problem.is_none(),
        );
        if problem.is_some() {
            self.attachment.borrow_mut().confirm_when_ready = false;
        }
        self.render_context();
        self.mention_hint(self.mention_list.is_visible());
        if self.model.borrow().dialog == Some(Dialog::Upload) {
            self.render_attachment(app);
        }
    }

    pub(super) fn activate_safety(&self, app: &App) {
        if self.model.borrow().connection_status == ConnectionStatus::SessionExpired {
            self.sign_in_again(app);
        } else {
            self.open_dialog(app, Dialog::Verification);
        }
    }

    pub(super) fn sign_in_again(&self, app: &App) {
        let model = self.model.borrow();
        if model.connection_status != ConnectionStatus::SessionExpired {
            return;
        }
        if model.logout_busy {
            drop(model);
            self.set_status("Wait for logout to finish before signing in again.");
            return;
        }
        if !model.pending.is_empty() {
            drop(model);
            self.set_status("Wait for your message to settle before signing in again.");
            return;
        }
        drop(model);
        let _ = app.proxy().send(Navigation::SignIn);
    }
}
