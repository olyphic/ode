//! Emoji completion edits the native buffer in place, preserving history, caret, and draft context.
use super::*;

impl ClientUi {
    pub(super) fn accept_emoji(&self, app: &App) {
        let choice = self
            .model
            .borrow()
            .emoji_candidates
            .get(self.mention_list.selected())
            .cloned();
        let Some(choice) = choice else {
            return;
        };
        let text = self.composer.text();
        let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        else {
            return;
        };
        if let Some(completion) = emoji_completion::complete(&text, cursor, &choice) {
            self.apply_emoji_completion(app, completion);
        }
    }

    pub(super) fn complete_emoji_on_colon(&self, app: &App) -> bool {
        if self
            .composer
            .view()
            .selection()
            .ok()
            .flatten()
            .is_some_and(|(start, end)| start != end)
        {
            return false;
        }
        let text = self.composer.text();
        let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        else {
            return false;
        };
        // Reuse an existing closing colon when editing immediately before it. Otherwise resolve
        // the hypothetical key press, then map its token range back to the original buffer.
        let completion = if text[cursor..].starts_with(':') {
            emoji_completion::closed_completion(&text, cursor + 1)
        } else {
            let mut typed = text.clone();
            typed.insert(cursor, ':');
            emoji_completion::closed_completion(&typed, cursor + 1).map(|mut completion| {
                completion.end -= 1;
                completion
            })
        };
        completion.is_some_and(|completion| self.apply_emoji_completion(app, completion))
    }

    fn apply_emoji_completion(&self, app: &App, completion: emoji_completion::Completion) -> bool {
        let original = self.composer.text();
        let Some(suffix) = original.get(completion.end..) else {
            return false;
        };
        let Some(replacement_end) = completion.text.len().checked_sub(suffix.len()) else {
            return false;
        };
        let Some(replacement) = completion.text.get(completion.start..replacement_end) else {
            return false;
        };
        if !original.is_char_boundary(completion.start) ||
            completion.text[..completion.start] != original[..completion.start] ||
            !completion.text.ends_with(suffix) ||
            replacement.is_empty()
        {
            return false;
        }
        // The pinned native selection replacement produces separate delete/insert undo steps.
        // An undoable update on the existing buffer keeps earlier history and groups conversion.
        if self.composer.buffer().set_text(&completion.text, true).is_err() {
            return false;
        }
        if let Ok(offset) = self.composer.buffer().byte_index_to_cell_offset(completion.cursor) {
            self.composer.set_cursor_offset(offset);
        }
        self.model.borrow_mut().draft.text = completion.text;
        self.mention_list.visible(false);
        self.composer.focus();
        self.update_mentions(app);
        app.request_redraw();
        true
    }
}
