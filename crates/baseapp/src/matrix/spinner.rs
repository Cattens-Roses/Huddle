//! The spinning Huddle logo shown wherever something is still loading.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, AnyElement, Div, Hsla, Pixels, SharedString, Transformation, div,
    px, radians, svg,
};

const TURN: Duration = Duration::from_millis(1400);

/// The logo, turning once every 1.4 seconds.
pub(super) fn spinner(id: impl Into<SharedString>, size: Pixels, color: Hsla) -> AnyElement {
    svg()
        .path(icons::path("icons/huddle.svg"))
        .size(size)
        .flex_none()
        .text_color(color)
        .with_animation(id.into(), Animation::new(TURN).repeat(), |logo, delta| {
            logo.with_transformation(Transformation::rotate(radians(
                std::f32::consts::TAU * delta,
            )))
        })
        .into_any_element()
}

/// A spinner beside its message, for a spot that is still loading.
pub(super) fn loading(
    id: impl Into<SharedString>,
    message: impl IntoElement,
    size: Pixels,
    color: Hsla,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(color)
        .child(spinner(id, size, color))
        .child(message)
}

/// A spinner above its message, for a whole empty area that is still loading.
pub(super) fn loading_area(
    id: impl Into<SharedString>,
    message: impl IntoElement,
    color: Hsla,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .text_color(color)
        .child(spinner(id, px(40.), color))
        .child(message)
}
