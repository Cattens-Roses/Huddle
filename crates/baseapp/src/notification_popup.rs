//! Persistent, non-activating desktop popups, following Zed's legacy agent behavior:
//! https://github.com/zed-industries/zed/blob/e442ac5b7dd64dba7b898dcce325ec5ef79b0d11/crates/agent_ui/src/ui/agent_notification.rs
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, DisplayId, Global, Pixels, SharedString, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, div, point, px, size,
};
use std::time::Duration;
use ui::{ActiveTheme as _, Button, Text};

const LIMIT: usize = 3;
const TOP_MARGIN: f32 = 40.;
const QUEUE_LIMIT: usize = 128;
const CARD_HEIGHT: f32 = 116.;

#[derive(Clone)]
struct Notice {
    tag: String,
    title: String,
    body: String,
}
#[derive(Default)]
struct Queue {
    notices: Vec<Notice>,
}
impl Queue {
    fn push(&mut self, tag: &str, title: &str, body: &str) {
        self.dismiss(tag);
        self.notices.push(Notice {
            tag: tag.into(),
            title: title.chars().take(200).collect(),
            body: body.chars().take(500).collect(),
        });
        if self.notices.len() > QUEUE_LIMIT {
            self.notices.remove(0);
        }
    }
    fn dismiss(&mut self, tag: &str) {
        self.notices.retain(|notice| notice.tag != tag);
    }
}

#[derive(Default)]
struct Popups {
    queue: Queue,
    windows: Vec<WindowHandle<Popup>>,
    focus: FocusWatch<NativeFocus>,
    watching_focus: bool,
}
impl Global for Popups {}
struct Popup {
    display: DisplayId,
    available: Bounds<Pixels>,
}

#[derive(Default)]
struct FocusWatch<T> {
    last: Option<T>,
}
impl<T: Copy + PartialEq> FocusWatch<T> {
    fn changed(&mut self, next: Option<T>) -> bool {
        next.is_some_and(|next| self.last.replace(next).is_some_and(|last| last != next))
    }
}
#[cfg(target_os = "windows")]
type NativeFocus = usize;
#[cfg(not(target_os = "windows"))]
type NativeFocus = Option<gpui::WindowId>;

fn focused_window(cx: &App) -> Option<NativeFocus> {
    #[cfg(target_os = "windows")]
    {
        let _ = cx;
        let hwnd = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        (!hwnd.is_null()).then_some(hwnd as usize)
    }
    #[cfg(not(target_os = "windows"))]
    {
        // GPUI exposes app activation here; Wayland forbids generic foreign-window queries.
        Some(cx.active_window().map(|handle| handle.window_id()))
    }
}

fn watch_focus(cx: &mut App) {
    if cx.global::<Popups>().watching_focus {
        return;
    }
    cx.global_mut::<Popups>().watching_focus = true;
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            if !cx.update(|cx| {
                let current = focused_window(cx);
                let state = cx.global_mut::<Popups>();
                let switched = !state.queue.notices.is_empty() && state.focus.changed(current);
                if switched {
                    clear(cx);
                }
                let state = cx.global_mut::<Popups>();
                let running = !state.queue.notices.is_empty();
                state.watching_focus = running;
                running
            }) {
                break;
            }
        }
    })
    .detach();
}

fn card_height(cx: &App) -> Pixels {
    px((CARD_HEIGHT * (cx.theme().font_size / px(14.)).max(1.)).round())
}

fn bounds(available: Bounds<Pixels>, count: usize, card_height: Pixels) -> Bounds<Pixels> {
    let width = px(380.).min((available.size.width - px(16.)).max(px(1.)));
    let height = ((card_height + px(8.)) * count.min(LIMIT) as f32 + px(8.))
        .min((available.size.height - px(TOP_MARGIN + 8.)).max(px(1.)));
    Bounds::new(
        point(
            available.right() - width - px(8.),
            available.top() + px(TOP_MARGIN),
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
        state.focus = Default::default();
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
            margin: Some((px(TOP_MARGIN), px(8.), px(0.), px(0.))),
            keyboard_interactivity: KeyboardInteractivity::None,
            exclusive_zone: Some(px(0.)),
            ..Default::default()
        });
    }
    WindowKind::PopUp
}

pub fn show(title: &str, body: &str, tag: &str, cx: &mut App) -> bool {
    let current = focused_window(cx);
    let switched = cx.default_global::<Popups>().focus.changed(current);
    if switched {
        clear(cx);
    }
    cx.global_mut::<Popups>().focus.changed(current);
    cx.default_global::<Popups>().queue.push(tag, title, body);
    // Keep popups only on the primary display, including after display settings change.
    let primary = cx.primary_display();
    let expected = primary.as_ref().map(|display| display.id());
    let handles = cx.global::<Popups>().windows.clone();
    let mut retained = Vec::new();
    for handle in handles {
        if handle
            .update(cx, |popup, window, _| {
                let keep = Some(popup.display) == expected;
                if !keep {
                    window.remove_window();
                }
                keep
            })
            .unwrap_or(false)
        {
            retained.push(handle);
        }
    }
    cx.global_mut::<Popups>().windows = retained;
    refresh(cx);
    if cx.global::<Popups>().windows.is_empty() {
        let count = cx.global::<Popups>().queue.notices.len();
        if let Some(display) = primary {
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
    watch_focus(cx);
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
                    // The card draws its own border; suppress the extra Windows 11 frame.
                    use windows_sys::Win32::Graphics::Dwm::{
                        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
                    };
                    let color = DWMWA_COLOR_NONE;
                    DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_BORDER_COLOR as u32,
                        &color as *const u32 as *const _,
                        std::mem::size_of_val(&color) as u32,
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
        div()
            .id("desktop-notifications")
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .children(notices.into_iter().rev().map(|notice| {
                let tag = notice.tag.clone();
                let open = notice.tag.clone();
                div()
                    .id(SharedString::from(format!("notification-{}", notice.tag)))
                    .flex()
                    .items_start()
                    .flex_none()
                    .h(height)
                    .gap_3()
                    .p_3()
                    .rounded(theme.radius * 2.)
                    .bg(theme.popover.opacity(1.))
                    .border_1()
                    .border_color(theme.border)
                    .shadow_sm()
                    .cursor_pointer()
                    .hover(|style| style.border_color(theme.muted_foreground.opacity(0.5)))
                    .child(
                        div()
                            .mt_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .size(px(30.))
                            .rounded(theme.radius * 1.5)
                            .bg(theme.secondary.opacity(1.))
                            .child(
                                gpui::svg()
                                    .path(icons::path("icons/message-square.svg"))
                                    .size_4()
                                    .text_color(theme.foreground),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(gpui::FontWeight::MEDIUM)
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
                                                cx.stop_propagation();
                                                let tag = tag.clone();
                                                cx.defer(move |cx| {
                                                    crate::presence::dismiss(&tag, cx)
                                                });
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme.text(Text::Small).max(px(13.)))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(notice.title),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .line_clamp(2)
                                    .text_size(theme.text(Text::Small))
                                    .line_height(theme.text(Text::Small) + px(3.))
                                    .text_color(theme.foreground)
                                    .child(notice.body),
                            ),
                    )
                    .on_click(move |_, _, cx| {
                        let tag = open.clone();
                        cx.defer(move |cx| {
                            crate::presence::dismiss(&tag, cx);
                            crate::presence::open_alert(&tag, cx);
                        });
                    })
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_window_switch_is_detected_without_treating_transient_no_focus_as_a_switch() {
        let mut focus = FocusWatch::default();
        assert!(!focus.changed(Some(10usize)));
        assert!(!focus.changed(Some(10)));
        assert!(!focus.changed(None));
        assert!(focus.changed(Some(20)));
        assert!(!focus.changed(Some(20)));
    }
    #[test]
    fn notifications_replace_by_room_without_dismissing_other_pending_rooms() {
        let mut queue = Queue::default();
        queue.push("a", "First", "old body");
        for tag in ["b", "c", "d"] {
            queue.push(tag, "title", "body");
        }
        queue.push("a", "Latest", "new body");
        assert_eq!(queue.notices.len(), 4);
        assert_eq!(queue.notices.last().unwrap().body, "new body");
        assert!(queue.notices.iter().any(|notice| notice.tag == "b"));
        queue.dismiss("a");
        assert_eq!(queue.notices.len(), 3);
        assert!(queue.notices.iter().all(|notice| notice.tag != "a"));
    }

    #[test]
    fn pending_notification_queue_is_bounded_without_limiting_it_to_visible_cards() {
        let mut queue = Queue::default();
        for i in 0..QUEUE_LIMIT + 1 {
            queue.push(&i.to_string(), "title", "body");
        }
        assert_eq!(queue.notices.len(), QUEUE_LIMIT);
        assert!(queue.notices.len() > LIMIT);
        assert!(queue.notices.iter().all(|notice| notice.tag != "0"));
        queue.dismiss("missing-room");
        assert_eq!(queue.notices.len(), QUEUE_LIMIT);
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
}
