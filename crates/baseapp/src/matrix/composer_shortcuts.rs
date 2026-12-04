use super::*;
use gpui::Focusable as _;
use matrix_sdk::ruma::UserId;

impl Timeline {
    pub(super) fn last_editable_message(
        &self,
        user: &UserId,
        thread: Option<&EventId>,
    ) -> Option<&Message> {
        let editable = |message: &&Message| {
            message.sender == user && message.id.is_some() && message.kind == MessageKind::Text
        };
        match thread {
            None => self.messages.iter().rev().find(editable),
            Some(root) => self
                .threads
                .get(root)
                .and_then(|messages| messages.iter().rev().find(editable))
                .or_else(|| self.find(root).filter(editable)),
        }
    }
}

impl MatrixClient {
    pub(super) fn composer_key(
        &mut self,
        spot: Spot,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "up"
            && !modifiers.control
            && !modifiers.platform
            && !modifiers.alt
            && !modifiers.shift
            && self.editing.is_none()
            && self.attachment.is_none()
            && self.compressing.is_none()
        {
            let input = match spot {
                Spot::Main => &self.draft,
                Spot::Thread => &self.thread_draft,
            }
            .read(cx);
            if input.text().is_empty() && input.focus_handle(cx).is_focused(window) {
                let thread = match spot {
                    Spot::Main => None,
                    Spot::Thread => self.thread.as_deref(),
                };
                // A closed thread must not fall back to the main conversation.
                if spot == Spot::Main || thread.is_some() {
                    let message = self
                        .room
                        .as_ref()
                        .and_then(|room| self.timelines.get(room))
                        .and_then(|timeline| {
                            self.me
                                .as_ref()
                                .and_then(|me| timeline.last_editable_message(&me.id, thread))
                        })
                        .cloned();
                    if let Some(message) = message {
                        self.start_edit(&message, spot, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }
        self.mention_key(spot, event, window, cx);
    }
}
