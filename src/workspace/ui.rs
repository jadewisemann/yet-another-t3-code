use super::*;

pub(super) fn input_box(input: Entity<TextInput>, p: Palette) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.background)
        .child(input)
}

pub(super) fn chip(label: &'static str, color: Hsla, p: Palette) -> impl IntoElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .border_1()
        .border_color(color)
        .text_color(color)
        .bg(p.background)
        .child(label)
}

pub(super) fn dynamic_button(id: String, label: String, p: Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .border_color(p.border)
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
}

pub(super) fn button(id: &'static str, label: String, p: Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .border_color(p.border)
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
}

/// The main action of a screen: filled, so it stands out from the other buttons.
pub(super) fn primary_button(
    id: &'static str,
    label: String,
    p: Palette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .bg(p.text)
        .text_color(p.background)
        .hover(|s| s.opacity(0.85))
        .child(label)
}
