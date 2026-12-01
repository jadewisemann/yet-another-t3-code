use super::*;

impl Workspace {
    pub(super) fn scroll_to_end(&self) {
        let count = self.visible_messages().count();
        if count > 0 {
            self.scroll.scroll_to_item(count - 1);
        }
    }

    pub(super) fn visible_messages(&self) -> impl Iterator<Item = &ConversationMessage> {
        self.messages
            .iter()
            .filter(|m| m.workflow_script != Some(true) && !(m.text.is_empty() && !m.streaming))
    }

    pub(super) fn render_messages(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let message_font = cx.global::<Theme>().message_font.clone();
        let mut column = div()
            .id("messages")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_8()
            .py_6()
            .flex()
            .flex_col()
            .gap_5();
        if self.selected_thread.is_none() {
            return column
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_2xl()
                        .when_some(message_font.clone(), |el, font| el.font_family(font))
                        .child("What should we work on?"),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .child(if self.current_project_id().is_some() {
                            "Your first message starts a new thread in this project."
                        } else {
                            "Add a project folder to start."
                        }),
                )
                .child(self.render_setup(p, cx))
                .into_any_element();
        }
        if !self.messages_loaded {
            return column
                .items_center()
                .justify_center()
                .child(div().text_color(p.muted).child("Loading…"))
                .into_any_element();
        }
        for message in self.visible_messages() {
            let body = if message.text.is_empty() && message.streaming {
                "…".to_string()
            } else {
                message.text.clone()
            };
            let element = match message.role.as_str() {
                "user" => {
                    let names: Vec<String> = message
                        .attachments
                        .iter()
                        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                        .map(|n| format!("📎 {n}"))
                        .collect();
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap_1()
                        .child(
                            div()
                                .max_w(px(640.))
                                .px_4()
                                .py_2p5()
                                .rounded_2xl()
                                .bg(p.user_bubble)
                                .child(body),
                        )
                        .when(!names.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .children(names),
                            )
                        })
                }
                "assistant" => div().child(
                    div()
                        .max_w(px(760.))
                        .line_height(gpui::relative(1.6))
                        .when_some(message_font.clone(), |el, font| el.font_family(font))
                        .child(body),
                ),
                "error" => div().child(
                    div()
                        .max_w(px(760.))
                        .px_4()
                        .py_2p5()
                        .rounded_xl()
                        .border_1()
                        .border_color(p.danger)
                        .text_sm()
                        .text_color(p.danger)
                        .child(body),
                ),
                _ => div().text_sm().text_color(p.muted).child(body),
            };
            column = column.child(element);
        }
        column.into_any_element()
    }
}
