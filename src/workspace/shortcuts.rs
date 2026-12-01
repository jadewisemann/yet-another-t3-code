use super::*;
use crate::commands::COMMANDS;

impl Workspace {
    pub(super) fn toggle_shortcuts(
        &mut self,
        _: &ToggleShortcuts,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shortcuts_visible = !self.shortcuts_visible;
        cx.notify();
    }

    pub(super) fn render_shortcuts(&self, p: Palette, window: &Window) -> AnyElement {
        let mut rows = div().flex().flex_col().gap_1();
        for command in COMMANDS {
            let keys = window.keystroke_text_for(command.action().as_ref());
            rows = rows.child(
                div()
                    .flex()
                    .justify_between()
                    .gap_6()
                    .child(command.title)
                    .child(div().text_color(p.muted).child(if keys.is_empty() {
                        "unbound".to_string()
                    } else {
                        keys
                    })),
            );
        }
        div()
            .absolute()
            .top(px(64.))
            .right(px(24.))
            .w(px(360.))
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Shortcuts"))
            .child(rows)
            .child(div().text_xs().text_color(p.muted).child(format!(
                "Change them in {}",
                config::config_file("keymap.json").display()
            )))
            .into_any_element()
    }
}
