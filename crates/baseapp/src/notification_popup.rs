//! Non-activating desktop popups. WindowKind::PopUp / focus:false follows Zed:
//! https://github.com/zed-industries/zed/blob/main/crates/collab_ui/src/collab_ui.rs
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, DisplayId, Global, Pixels, SharedString, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, div, point, px, size,
};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use ui::{ActiveTheme as _, Button, Text};

const LIMIT: usize = 3;
const LIFETIME: Duration = Duration::from_secs(8);
const CARD_HEIGHT: f32 = 142.;

#[derive(Clone)]
struct Notice {
    tag: String,
    title: String,
    body: String,
    expires: Instant,
}
#[derive(Default)]
struct Queue {
    notices: Vec<Notice>,
}
impl Queue {
    fn push(&mut self, tag: &str, title: &str, body: &str, now: Instant) {
        self.dismiss(tag);
        self.notices.push(Notice {
            tag: tag.into(),
            title: title.chars().take(200).collect(),
            body: body.chars().take(500).collect(),
            expires: now + LIFETIME,
        });
        if self.notices.len() > LIMIT {
            self.notices.remove(0);
        }
    }
    fn dismiss(&mut self, tag: &str) {
        self.notices.retain(|notice| notice.tag != tag);
    }
    fn expire(&mut self, now: Instant) -> bool {
        let before = self.notices.len();
        self.notices.retain(|notice| notice.expires > now);
        before != self.notices.len()
    }
    fn extend(&mut self, now: Instant) {
        for notice in &mut self.notices {
            notice.expires = now + LIFETIME;
        }
    }
}

#[derive(Default)]
struct Popups {
    queue: Queue,
    windows: Vec<WindowHandle<Popup>>,
    hovered: HashSet<DisplayId>,
    running: bool,
}
impl Global for Popups {}
struct Popup {
    display: DisplayId,
    available: Bounds<Pixels>,
}

fn card_height(cx: &App) -> Pixels {
    px((CARD_HEIGHT * (cx.theme().font_size / px(14.)).max(1.)).round())
}

fn bounds(available: Bounds<Pixels>, count: usize, card_height: Pixels) -> Bounds<Pixels> {
    let width = px(380.).min((available.size.width - px(16.)).max(px(1.)));
    let height = ((card_height + px(8.)) * count.min(LIMIT) as f32 + px(8.))
        .min((available.size.height - px(32.)).max(px(1.)));
    Bounds::new(
        point(
            available.right() - width - px(8.),
            available.top() + px(16.),
        ),
        size(width, height),
    )
}

fn refresh(cx: &mut App) {
    let Some(state) = cx.try_global::<Popups>() else {
        return;
    };
    let windows = state.windows.clone();
    let count = state.queue.notices.len();
    let height = card_height(cx);
    if count == 0 {
        let state = cx.global_mut::<Popups>();
        state.windows.clear();
        state.hovered.clear();
    }
    let mut alive = Vec::new();
    for handle in windows {
        if handle
            .update(cx, |view, window, cx| {
                if count == 0 {
                    window.remove_window();
                } else {
                    window.resize(bounds(view.available, count, height).size);
                    cx.notify();
                }
            })
            .is_ok()
            && count > 0
        {
            alive.push(handle);
        }
    }
    cx.global_mut::<Popups>().windows = alive;
}

pub fn clear(cx: &mut App) {
    if cx.has_global::<Popups>() {
        cx.global_mut::<Popups>().queue.notices.clear();
    }
    refresh(cx);
}
pub fn dismiss(tag: &str, cx: &mut App) {
    if cx.has_global::<Popups>() {
        cx.global_mut::<Popups>().queue.dismiss(tag);
    }
    refresh(cx);
}

fn kind() -> WindowKind {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        return WindowKind::LayerShell(LayerShellOptions {
            namespace: "huddle-notifications".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::RIGHT,
            margin: Some((px(16.), px(8.), px(0.), px(0.))),
            keyboard_interactivity: KeyboardInteractivity::None,
            exclusive_zone: Some(px(0.)),
            ..Default::default()
        });
    }
    WindowKind::PopUp
}

pub fn show(title: &str, body: &str, tag: &str, cx: &mut App) -> bool {
    cx.default_global::<Popups>()
        .queue
        .push(tag, title, body, Instant::now());
    refresh(cx);
    if cx.global::<Popups>().windows.is_empty() {
        let count = cx.global::<Popups>().queue.notices.len();
        for display in cx.displays() {
            let available = display.visible_bounds();
            let id = display.id();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds(
                    available,
                    count,
                    card_height(cx),
                ))),
                titlebar: None,
                focus: false,
                show: true,
                kind: kind(),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: Some(id),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("huddle".into()),
                ..Default::default()
            };
            match cx.open_window(options, |window, cx| {
                window.set_rem_size(cx.theme().font_size);
                prevent_activation(window);
                cx.new(|_| Popup {
                    display: id,
                    available,
                })
            }) {
                Ok(handle) => cx.global_mut::<Popups>().windows.push(handle),
                Err(error) => {
                    log::warn!("Custom notification window unavailable on a display: {error:#}")
                }
            }
        }
    }
    if cx.global::<Popups>().windows.is_empty() {
        cx.global_mut::<Popups>().queue.notices.clear();
        return false;
    }
    refresh(cx);
    if !cx.global::<Popups>().running {
        cx.global_mut::<Popups>().running = true;
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if !cx.update(|cx| {
                    let state = cx.global_mut::<Popups>();
                    let changed = state.hovered.is_empty() && state.queue.expire(Instant::now());
                    let running = !state.queue.notices.is_empty();
                    state.running = running;
                    if changed {
                        refresh(cx);
                    }
                    running
                }) {
                    break;
                }
            }
        })
        .detach();
    }
    true
}

fn prevent_activation(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE,
        };
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
                unsafe {
                    SetWindowLongPtrW(
                        hwnd,
                        GWL_EXSTYLE,
                        GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | WS_EX_NOACTIVATE as isize,
                    );
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let notices = cx.global::<Popups>().queue.notices.clone();
        let height = card_height(cx);
        let desired = bounds(self.available, notices.len(), height).size;
        let actual = window.viewport_size();
        if f32::from(actual.width - desired.width).abs() > 1.
            || f32::from(actual.height - desired.height).abs() > 1.
        {
            window.resize(desired);
        }
        let display = self.display;
        div()
            .id("desktop-notifications")
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .on_hover(move |hovered, _, cx| {
                let state = cx.global_mut::<Popups>();
                if *hovered {
                    state.hovered.insert(display);
                } else {
                    state.hovered.remove(&display);
                    state.queue.extend(Instant::now());
                }
            })
            .children(notices.into_iter().rev().map(|notice| {
                let tag = notice.tag.clone();
                let open = notice.tag.clone();
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .h(height)
                    .gap_2()
                    .p_3()
                    .rounded(theme.radius)
                    .bg(theme.popover.opacity(1.))
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child("Huddle"),
                            )
                            .child(
                                Button::new(SharedString::from(format!("dismiss-{tag}")))
                                    .ghost()
                                    .small()
                                    .icon("icons/x.svg")
                                    .tooltip("Dismiss")
                                    .on_click(move |_, _, cx| {
                                        let tag = tag.clone();
                                        cx.defer(move |cx| crate::presence::dismiss(&tag, cx));
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(theme.text(Text::Small))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(notice.title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.foreground)
                            .child(notice.body),
                    )
                    .child(
                        Button::new(SharedString::from(format!("view-{open}")))
                            .secondary()
                            .small()
                            .label("View")
                            .on_click(move |_, _, cx| {
                                let tag = open.clone();
                                cx.defer(move |cx| {
                                    crate::presence::dismiss(&tag, cx);
                                    crate::presence::open_alert(&tag, cx);
                                });
                            }),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_replace_by_room_are_bounded_and_expire() {
        let now = Instant::now();
        let mut queue = Queue::default();
        queue.push("a", "First", "secret", now);
        queue.push("a", "Latest", "new", now);
        assert_eq!(queue.notices.len(), 1);
        assert_eq!(queue.notices[0].title, "Latest");
        for tag in ["b", "c", "d"] {
            queue.push(tag, "title", "body", now);
        }
        assert_eq!(queue.notices.len(), LIMIT);
        assert!(!queue.notices.iter().any(|n| n.tag == "a"));
        queue.extend(now + LIFETIME);
        assert!(!queue.expire(now + LIFETIME));
        queue.dismiss("c");
        assert_eq!(queue.notices.len(), 2);
        assert!(queue.expire(now + LIFETIME * 2));
        assert!(queue.notices.is_empty());
    }
    #[test]
    fn popup_placement_respects_work_area_and_negative_display_origins() {
        let area = Bounds::new(point(px(-1920.), px(24.)), size(px(1920.), px(1056.)));
        let popup = bounds(area, 3, px(CARD_HEIGHT));
        assert!(popup.left() >= area.left());
        assert!(popup.right() <= area.right());
        assert!(popup.top() > area.top());
        assert!(popup.bottom() < area.bottom());
        let larger = bounds(area, 3, px(CARD_HEIGHT * 2.));
        assert!(larger.size.height > popup.size.height);
        assert!(larger.bottom() < area.bottom());
    }

    #[test]
    fn replacing_a_notification_does_not_inherit_the_previous_expiry() {
        let now = Instant::now();
        let mut queue = Queue::default();
        queue.push("room", "First", "old body", now);
        queue.push("room", "Second", "new body", now + Duration::from_secs(7));
        assert!(!queue.expire(now + LIFETIME));
        assert_eq!(queue.notices[0].body, "new body");
        assert!(queue.expire(now + Duration::from_secs(15)));
    }
}
