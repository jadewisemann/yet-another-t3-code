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

pub(super) fn chip(label: impl Into<SharedString>, color: Hsla, p: Palette) -> impl IntoElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .border_1()
        .border_color(color)
        .text_color(color)
        .bg(p.background)
        .child(label.into())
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
    id: impl Into<gpui::ElementId>,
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

/// The keys for an action as hints show them, or nothing when it has none. Actions bound
/// only on the approval card or in the terminal are found there.
pub(super) fn keys_for(window: &gpui::Window, action: &dyn gpui::Action) -> String {
    let keys = window.keystroke_text_for(action);
    if keys != action.name() {
        return keys;
    }
    ["RespondCard", "ReviewPanel", "Terminal"]
        .into_iter()
        .filter_map(|name| gpui::KeyContext::parse(name).ok())
        .find_map(|context| {
            window.highest_precedence_binding_for_action_in_context(action, context)
        })
        .map(|binding| {
            binding
                .keystrokes()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// A button label with its keys after it, when it has any.
pub(super) fn with_keys(label: String, keys: String) -> String {
    if keys.is_empty() {
        label
    } else {
        format!("{label}  {keys}")
    }
}
