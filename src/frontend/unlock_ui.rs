//! A masked, local-storage prompt. Secrets never enter native text/edit buffers.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opentui::prelude::*;
use zeroize::Zeroizing;

use super::super::auth_backend::{UnlockPrompt, UnlockPromptKind};
use super::super::components::{self, ActionRole};
use super::super::secret_field::SecretField;
use crate::secrets::UnlockInput;

#[derive(Clone)]
pub(super) struct UnlockUi {
    pub group: View,
    pub passphrase: Custom<SecretField>,
    pub confirmation: Custom<SecretField>,
    pub alternative: Text,
    description: Text,
    passphrase_group: View,
    confirmation_group: View,
    enabled: Rc<Cell<bool>>,
    prompt: Rc<RefCell<Option<UnlockPrompt>>>,
}

impl UnlockUi {
    pub fn new(app: &App) -> Self {
        let enabled = Rc::new(Cell::new(true));
        let passphrase = Custom::new(
            app,
            SecretField::new(enabled.clone(), app.theme(), "Enter your storage passphrase")
                .with_context("unlock.secret")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        let confirmation = Custom::new(
            app,
            SecretField::new(enabled.clone(), app.theme(), "Enter it again")
                .with_context("unlock.secret")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        let description = Text::new(app, "").fg(app.theme().muted);
        let passphrase_group = components::field_frame(app, "Storage passphrase", &passphrase);
        let confirmation_group = components::field_frame(app, "Confirm passphrase", &confirmation);
        let alternative =
            components::action_label(app, "Use a passphrase instead", ActionRole::Secondary);
        let group = View::new(app)
            .gap(1)
            .visible(false)
            .child(&description)
            .child(&passphrase_group)
            .child(&confirmation_group)
            .child(&alternative);
        Self {
            group,
            passphrase,
            confirmation,
            alternative,
            description,
            passphrase_group,
            confirmation_group,
            enabled,
            prompt: Rc::new(RefCell::new(None)),
        }
    }

    pub fn show(&self, prompt: UnlockPrompt) {
        self.clear_fields();
        self.enabled.set(true);
        self.description.set_text(match prompt.kind {
            UnlockPromptKind::CreatePassphrase => "Choose a local passphrase of at least 12 characters to protect this account’s saved data. This is separate from your Matrix password. Keep it safe; it cannot be reset here.",
            UnlockPromptKind::UnlockPassphrase => "Unlock this device’s saved account data. Enter your local storage passphrase, not your Matrix password.",
            UnlockPromptKind::KeyringUnavailable { .. } => "The system keychain could not be opened. Unlock your keychain and try again.",
        });
        let keyring = matches!(prompt.kind, UnlockPromptKind::KeyringUnavailable { .. });
        self.passphrase_group.visible(!keyring);
        self.confirmation_group
            .visible(prompt.kind == UnlockPromptKind::CreatePassphrase);
        self.alternative
            .visible(matches!(prompt.kind, UnlockPromptKind::KeyringUnavailable {
                can_create_passphrase: true
            }));
        *self.prompt.borrow_mut() = Some(prompt);
        self.group.visible(true);
        if !keyring {
            self.passphrase.focus();
        }
    }

    pub fn choose_passphrase(&self) -> bool {
        if self.prompt.borrow().as_ref().is_some_and(|prompt| {
            matches!(prompt.kind, UnlockPromptKind::KeyringUnavailable {
                can_create_passphrase: true
            })
        }) {
            self.show(UnlockPrompt {
                kind: UnlockPromptKind::CreatePassphrase,
                error: None,
            });
            true
        } else {
            false
        }
    }

    /// Availability descriptors contain no passphrase or native widget state.
    pub fn prompt_state(&self) -> std::rc::Weak<RefCell<Option<UnlockPrompt>>> {
        Rc::downgrade(&self.prompt)
    }

    pub fn ready(&self) -> bool {
        self.prompt.borrow().is_some()
    }

    pub fn title(&self) -> &'static str {
        match self.prompt.borrow().as_ref().map(|prompt| prompt.kind) {
            Some(UnlockPromptKind::CreatePassphrase) => "Protect this account",
            Some(UnlockPromptKind::UnlockPassphrase) => "Unlock account",
            _ => "Unlock secure storage",
        }
    }

    pub fn action_label(&self) -> &'static str {
        match self.prompt.borrow().as_ref().map(|prompt| prompt.kind) {
            Some(UnlockPromptKind::CreatePassphrase) => "Create secure storage",
            Some(UnlockPromptKind::UnlockPassphrase) => "Unlock",
            Some(UnlockPromptKind::KeyringUnavailable { .. }) => "Try keychain again",
            None => "Unlocking…",
        }
    }

    pub fn input(&self) -> Result<UnlockInput, String> {
        let kind = self
            .prompt
            .borrow()
            .as_ref()
            .map(|prompt| prompt.kind)
            .ok_or("Unlocking is already in progress.")?;
        if matches!(kind, UnlockPromptKind::KeyringUnavailable { .. }) {
            return Ok(UnlockInput::Keyring);
        }
        if self.passphrase.with(|field| field.secret.text.is_empty()) {
            self.passphrase.focus();
            return Err("Enter your storage passphrase.".into());
        }
        if kind == UnlockPromptKind::CreatePassphrase &&
            self.passphrase.with(|field| field.secret.text.chars().count() < 12)
        {
            self.passphrase.focus();
            return Err("Use at least 12 characters for the local storage passphrase.".into());
        }
        if kind == UnlockPromptKind::CreatePassphrase &&
            !self.passphrase.with(|field| {
                self.confirmation
                    .with(|confirmation| field.secret.text == confirmation.secret.text)
            })
        {
            self.confirmation.focus();
            return Err("The passphrases do not match. Confirm the same passphrase.".into());
        }
        let secret = Zeroizing::new(self.passphrase.update(|field| field.secret.take()));
        self.confirmation.update(|field| field.clear());
        Ok(UnlockInput::Passphrase(secret))
    }

    pub fn waiting(&self) {
        self.enabled.set(false);
        self.prompt.borrow_mut().take();
        self.clear_fields();
        self.alternative.visible(false);
    }

    fn clear_fields(&self) {
        self.passphrase.update(|field| field.clear());
        self.confirmation.update(|field| field.clear());
    }

    pub fn clear(&self) {
        self.clear_fields();
        self.prompt.borrow_mut().take();
        self.group.visible(false);
        self.enabled.set(false);
    }

    pub fn retheme(&self, app: &App) {
        let theme = app.theme();
        self.description.fg(theme.muted);
        self.passphrase.update(|field| field.theme = theme);
        self.confirmation.update(|field| field.theme = theme);
        components::restyle_action(app, &self.alternative, ActionRole::Secondary);
    }
}
