//! The conversation (S2): messages, and between them one line per run of things the agent
//! did, which opens into the list.

use super::*;
use crate::activity::{self, Activity, ActivityKind};
use crate::markdown::{self, Block, Inline, Span};
use gpui::{Div, HighlightStyle, StyledText, UnderlineStyle};

/// One row of the timeline.
pub(super) enum Entry<'a> {
    Message(&'a ConversationMessage),
    /// Things the agent did between two messages, in order.
    Activities(Vec<&'a Activity>),
}

impl Workspace {
    pub(super) fn scroll_to_end(&self) {
        let count = self.timeline_entries().len();
        if count > 0 {
            self.scroll.scroll_to_item(count - 1);
        }
    }

    pub(super) fn visible_messages(&self) -> impl Iterator<Item = &ConversationMessage> {
        self.messages
            .iter()
            .filter(|m| m.workflow_script != Some(true) && !(m.text.is_empty() && !m.streaming))
    }

    /// Messages and activities in time order, with each run of activities as one entry.
    pub(super) fn timeline_entries(&self) -> Vec<Entry<'_>> {
        let mut messages = self.visible_messages().peekable();
        let mut activities = self.activities.iter().peekable();
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let take_message = match (messages.peek(), activities.peek()) {
                (Some(m), Some(a)) => m.created_at <= a.started_at,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            if take_message {
                entries.push(Entry::Message(messages.next().unwrap()));
            } else {
                let activity = activities.next().unwrap();
                match entries.last_mut() {
                    Some(Entry::Activities(group)) => group.push(activity),
                    _ => entries.push(Entry::Activities(vec![activity])),
                }
            }
        }
        entries
    }

    fn toggle_activity_group(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.expanded_activity.remove(&key) {
            self.expanded_activity.insert(key);
        }
        cx.notify();
    }

    pub(super) fn render_messages(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.global::<Theme>();
        let message_font = theme.message_font.clone();
        let code_font = theme.code_font.clone();
        let mut column = div()
            .id("messages")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_8()
            .py_6()
            .flex()
            .flex_col()
            .gap_4();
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
                .into_any_element();
        }
        if !self.messages_loaded {
            return column
                .items_center()
                .justify_center()
                .child(div().text_color(p.muted).child("Loading…"))
                .into_any_element();
        }
        let queued = self.queued_message_ids();
        for entry in self.timeline_entries() {
            let element = match entry {
                Entry::Message(message) => self.render_message(
                    message,
                    queued.contains(&message.id),
                    p,
                    &message_font,
                    &code_font,
                ),
                Entry::Activities(group) => self.render_activity_group(&group, p, &code_font, cx),
            };
            column = column.child(element);
        }
        column.into_any_element()
    }

    /// User messages that wait behind the run in progress.
    fn queued_message_ids(&self) -> HashSet<String> {
        self.turns.queued_messages()
    }

    fn render_message(
        &self,
        message: &ConversationMessage,
        queued: bool,
        p: Palette,
        message_font: &Option<String>,
        code_font: &Option<String>,
    ) -> AnyElement {
        match message.role.as_str() {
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
                            .child(message.text.clone()),
                    )
                    .when(!names.is_empty() || queued, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .text_xs()
                                .text_color(p.muted)
                                .when(queued, |el| {
                                    el.child("Queued: sends when the current run ends")
                                })
                                .children(names),
                        )
                    })
                    .into_any_element()
            }
            "assistant" => {
                let body = if message.text.is_empty() && message.streaming {
                    div().text_color(p.muted).child("…").into_any_element()
                } else {
                    render_markdown(&message.text, p, code_font)
                };
                div()
                    .max_w(px(760.))
                    .line_height(gpui::relative(1.6))
                    .when_some(message_font.clone(), |el, font| el.font_family(font))
                    .child(body)
                    .into_any_element()
            }
            "error" => div()
                .max_w(px(760.))
                .px_4()
                .py_2p5()
                .rounded_xl()
                .border_1()
                .border_color(p.danger)
                .text_sm()
                .text_color(p.danger)
                .child(message.text.clone())
                .into_any_element(),
            _ => div()
                .text_sm()
                .text_color(p.muted)
                .child(message.text.clone())
                .into_any_element(),
        }
    }

    fn render_activity_group(
        &self,
        group: &[&Activity],
        p: Palette,
        code_font: &Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = group[0].id.clone();
        let open = self.expanded_activity.contains(&key);
        let running = group.iter().any(|a| a.is_running());
        let failed = group.iter().filter(|a| a.failed()).count();
        let status = if running {
            Some(("running…".to_string(), p.working))
        } else if failed > 0 {
            Some((format!("{failed} failed"), p.danger))
        } else {
            None
        };
        let duration = (!running)
            .then(|| activity::group_duration(group))
            .flatten()
            .map(activity::format_duration);
        let toggle_key = key.clone();
        let header = div()
            .id(SharedString::from(format!("activity-{key}")))
            .px_3()
            .py_1p5()
            .rounded_lg()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(p.muted)
            .cursor_pointer()
            .hover(|s| s.bg(p.row_hover))
            .child(div().w(px(10.)).child(if open { "▾" } else { "▸" }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(activity::summarize(group)),
            )
            .when_some(status, |el, (label, color)| {
                el.child(div().text_xs().text_color(color).child(label))
            })
            .when_some(duration, |el, d| el.child(div().text_xs().child(d)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_activity_group(toggle_key.clone(), cx)
            }));
        let mut block = div()
            .max_w(px(760.))
            .rounded_lg()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .flex()
            .flex_col()
            .child(header);
        if open {
            let mut list = div()
                .px_3()
                .pb_2()
                .pl(px(30.))
                .flex()
                .flex_col()
                .gap_1p5()
                .text_sm();
            for activity in group {
                list = list.child(render_activity(activity, p, code_font));
            }
            block = block.child(list);
        }
        block.into_any_element()
    }
}

fn render_activity(activity: &Activity, p: Palette, code_font: &Option<String>) -> AnyElement {
    let mono = |el: Div| el.when_some(code_font.clone(), |el, font| el.font_family(font));
    let line = |verb: &str, what: String| {
        div()
            .flex()
            .gap_1p5()
            .overflow_hidden()
            .child(div().text_color(p.muted).child(verb.to_string()))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(what),
            )
    };
    match &activity.kind {
        ActivityKind::Command {
            command,
            output,
            exit_code,
        } => {
            let tail: Option<String> = output.as_ref().filter(|o| !o.trim().is_empty()).map(|o| {
                let lines: Vec<&str> = o.trim_end().lines().collect();
                let start = lines.len().saturating_sub(8);
                let mut text = lines[start..].join("\n");
                if start > 0 {
                    text = format!("… {start} more lines\n{text}");
                }
                text
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(mono(div().flex_1().min_w_0().child(format!("$ {command}"))))
                        .when_some(exit_code.filter(|c| *c != 0), |el, code| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(p.danger)
                                    .child(format!("exit {code}")),
                            )
                        })
                        .when(activity.is_running(), |el| {
                            el.child(div().text_xs().text_color(p.working).child("running…"))
                        }),
                )
                .when_some(tail, |el, tail| {
                    el.child(mono(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(p.background)
                            .text_xs()
                            .text_color(p.muted)
                            .child(tail),
                    ))
                })
                .into_any_element()
        }
        ActivityKind::FileChange { files } => div()
            .flex()
            .flex_col()
            .children(files.iter().map(|(op, path)| {
                let verb = match op.as_str() {
                    "add" | "create" => "Created",
                    "delete" | "remove" => "Deleted",
                    _ => "Edited",
                };
                line(verb, path.clone())
            }))
            .into_any_element(),
        ActivityKind::Read { what } => line("Read", what.clone()).into_any_element(),
        ActivityKind::WebSearch { query } => line("Searched", query.clone()).into_any_element(),
        ActivityKind::Tool { name, detail } => line(name, detail.clone()).into_any_element(),
    }
}

/// Styles for the marks of one run of text, merged where marks nest.
fn highlights(inline: &Inline, p: Palette) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut cuts: Vec<usize> = inline
        .spans
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for pair in cuts.windows(2) {
        let range = pair[0]..pair[1];
        let mut style = HighlightStyle::default();
        let mut any = false;
        for (r, span) in &inline.spans {
            if r.start <= range.start && range.end <= r.end {
                any = true;
                match span {
                    Span::Bold => style.font_weight = Some(FontWeight::SEMIBOLD),
                    Span::Code => style.background_color = Some(p.row_selected),
                    Span::Link => {
                        style.color = Some(p.accent);
                        style.underline = Some(UnderlineStyle {
                            thickness: px(1.),
                            color: Some(p.accent),
                            wavy: false,
                        });
                    }
                }
            }
        }
        if any && !range.is_empty() {
            out.push((range, style));
        }
    }
    out
}

fn styled(inline: &Inline, p: Palette) -> StyledText {
    StyledText::new(inline.text.clone()).with_highlights(highlights(inline, p))
}

/// An agent message, with its Markdown shown as formatting.
pub(super) fn render_markdown(text: &str, p: Palette, code_font: &Option<String>) -> AnyElement {
    let mut column = div().flex().flex_col().gap_2();
    for block in markdown::parse(text) {
        let element = match block {
            Block::Heading(level, inline) => div()
                .mt_1()
                .font_weight(FontWeight::SEMIBOLD)
                .when(level <= 2, |el| el.text_lg())
                .child(styled(&inline, p))
                .into_any_element(),
            Block::Paragraph(inline) => div().child(styled(&inline, p)).into_any_element(),
            Block::Item {
                marker,
                depth,
                text,
            } => div()
                .flex()
                .gap_2()
                .pl(px(depth as f32 * 18.))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(14.))
                        .text_color(p.muted)
                        .child(marker),
                )
                .child(div().flex_1().min_w_0().child(styled(&text, p)))
                .into_any_element(),
            Block::Quote(inline) => div()
                .pl_3()
                .border_l_2()
                .border_color(p.border)
                .text_color(p.muted)
                .child(styled(&inline, p))
                .into_any_element(),
            Block::Code { text, .. } => div()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .text_sm()
                .line_height(gpui::relative(1.45))
                .when_some(code_font.clone(), |el, font| el.font_family(font))
                .child(text)
                .into_any_element(),
            Block::Rule => div().h(px(1.)).bg(p.border).into_any_element(),
        };
        column = column.child(element);
    }
    column.into_any_element()
}
