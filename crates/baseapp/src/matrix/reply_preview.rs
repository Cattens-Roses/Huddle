use super::*;

#[derive(Clone)]
pub(super) enum State {
    Loading,
    Ready(Box<Message>),
    Missing,
    Deleted,
}
pub(super) fn weight(state: &State) -> usize {
    match state {
        State::Ready(message) => {
            message.body.len() * 4
                + message.sender_name.len()
                + message
                    .picture
                    .as_ref()
                    .map_or(0, |picture| picture.name.len() + picture.key.len())
                + 1024
        }
        _ => 64,
    }
}
pub(super) fn key(room: &OwnedRoomId, event: &OwnedEventId) -> String {
    format!("{room}/{event}")
}
fn label(message: &Message) -> String {
    let caption = rich::preview(&message.rich);
    match message.kind {
        MessageKind::Image if !caption.trim().is_empty() => caption,
        MessageKind::Image => message
            .picture
            .as_ref()
            .map(|picture| picture.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Image".into()),
        MessageKind::Encrypted => "Encrypted message".into(),
        _ => caption,
    }
}

impl MatrixClient {
    pub(super) fn reply_source(&self, target: &OwnedEventId) -> Option<Message> {
        if let Some(message) = self.timeline().and_then(|timeline| timeline.find(target)) {
            return Some(message.clone());
        }
        let room = self.room.as_ref()?;
        let key = key(room, target);
        let mut cache = self.reply_previews.borrow_mut();
        match cache.get(&key) {
            Some(State::Ready(message)) => Some((**message).clone()),
            Some(_) => None,
            None => {
                cache.insert(key, State::Loading);
                self.command(Command::LoadReply {
                    room: room.clone(),
                    event: target.clone(),
                });
                None
            }
        }
    }

    pub(super) fn reply_image(
        &self,
        id: &str,
        picture: &Picture,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reveal_key = format!("{id}-reply-image-{}", picture.key);
        if self.media_spoilers.hidden(&reveal_key) {
            return div()
                .size(px(40.))
                .flex_none()
                .rounded(px(5.))
                .overflow_hidden()
                .child(self.spoiler_cover(&reveal_key, true, cx))
                .into_any_element();
        }
        let theme = *cx.theme();
        let source = picture
            .thumbnail
            .clone()
            .unwrap_or_else(|| picture.source.clone());
        let key = if picture.thumbnail.is_none() && matches!(&source, MediaSource::Encrypted(_)) {
            picture.key.clone() // Reuse the original's decoded asset for encrypted images.
        } else {
            format!("{}#reply-thumb", picture.key)
        };
        let media = self.want(&key, source, Some((80, 80, true)));
        let open = picture.clone();
        div()
            .id(SharedString::from(format!("{id}-reply-image")))
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(40.))
            .rounded(px(5.))
            .overflow_hidden()
            .bg(theme.secondary)
            .cursor_pointer()
            .child(match media {
                Media::Ready(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                _ => icon("icons/image.svg", px(18.), theme.muted_foreground).into_any_element(),
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_picture(open.clone(), cx);
            }))
            .into_any_element()
    }

    pub(super) fn reply_text(&self, message: &Message) -> String {
        label(message)
    }

    pub(super) fn update_reply_relation(&self, room: &OwnedRoomId, event: &Event) {
        match event {
            Event::Redact(target) => self
                .reply_previews
                .borrow_mut()
                .insert(key(room, target), State::Deleted),
            Event::Edit {
                target,
                sender,
                body,
                rich,
            } => {
                let key = key(room, target);
                let state = self.reply_previews.borrow().get(&key).cloned();
                if let Some(State::Ready(mut message)) = state {
                    if &message.sender == sender {
                        message.body.clone_from(body);
                        message.rich.clone_from(rich);
                        self.reply_previews
                            .borrow_mut()
                            .insert(key, State::Ready(message));
                    }
                }
            }
            _ => {}
        }
    }
}
