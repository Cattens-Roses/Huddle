use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct State {
    enabled: bool,
    revealed: HashSet<String>,
}
impl State {
    fn set(&mut self, enabled: bool) -> bool {
        if self.enabled == enabled {
            return false;
        }
        self.enabled = enabled;
        self.reset();
        true
    }
    pub fn reset(&mut self) {
        self.revealed.clear();
    }
    pub fn hidden(&self, key: &str) -> bool {
        self.enabled && !self.revealed.contains(key)
    }
    fn reveal(&mut self, key: String) {
        self.revealed.insert(key);
    }
}

impl MatrixClient {
    pub fn set_media_spoilers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !self.media_spoilers.set(enabled) {
            return;
        }
        if enabled {
            self.close_picture(cx);
            if self
                .player_media
                .as_ref()
                .into_iter()
                .chain(self.pending_play.as_ref())
                .any(|media| {
                    media
                        .mime
                        .as_deref()
                        .is_some_and(|mime| mime.starts_with("video/"))
                })
            {
                self.close_media(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn spoiler_cover(
        &self,
        key: &str,
        small: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = *cx.theme();
        let key = key.to_owned();
        div()
            .id(SharedString::from(format!("spoiler-{key}")))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .size_full()
            .bg(media_ui::opaque(theme.secondary))
            .cursor_pointer()
            .hover(|style| style.bg(media_ui::opaque(theme.secondary_hover)))
            .child(icon(
                "icons/lock.svg",
                px(if small { 16. } else { 28. }),
                theme.muted_foreground,
            ))
            .when(!small, |cover| {
                cover
                    .child(
                        div()
                            .text_size(theme.text(Text::Small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child("Spoiler"),
                    )
                    .child(
                        div()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child("Click to reveal"),
                    )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.media_spoilers.reveal(key.clone());
                cx.notify();
            }))
    }

    pub(super) fn render_media_spoiler(
        &self,
        media: &Picture,
        key: &str,
        video: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, height) = if media.width > 0 && media.height > 0 {
            fit(media.width, media.height)
        } else {
            (320., 180.)
        };
        let (width, height) = (width.max(200.), height.max(120.));
        media_ui::card(cx)
            .mt_1()
            .w(px(width))
            .max_w_full()
            .child(
                div()
                    .w_full()
                    .aspect_ratio(width / height)
                    .child(self.spoiler_cover(key, false, cx)),
            )
            .child(
                media_ui::caption(
                    &media.name,
                    if video { "Video" } else { "Image" },
                    "Hidden".into(),
                    cx,
                )
                .child(self.media_more(
                    media,
                    SharedString::from(format!("{key}-hidden-options")),
                    cx,
                )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_spoilers_reveal_only_the_clicked_item_and_reset_on_navigation_or_toggle() {
        let mut state = State::default();
        assert!(!state.hidden("photo"));
        state.set(true);
        assert!(state.hidden("photo"));
        state.reveal("photo".into());
        assert!(!state.hidden("photo"));
        assert!(state.hidden("video"));
        assert!(!state.set(true));
        assert!(!state.hidden("photo"));
        state.reset();
        assert!(state.hidden("photo"));
        state.set(false);
        assert!(!state.hidden("video"));
        state.set(true);
        assert!(state.hidden("photo"));
    }
}
