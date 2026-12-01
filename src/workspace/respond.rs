//! The response card (S3): an approval or a question from the agent, shown where the
//! composer is. Enter approves, Option-Enter approves for the session, Escape denies.

use super::*;
use crate::activity::ActivityKind;

impl Workspace {
    pub(super) fn waiting_requests(&self) -> impl Iterator<Item = &RequestItem> {
        self.requests.iter().filter(|r| r.is_waiting())
    }

    /// The open thread's first approval that waits for an answer.
    pub(super) fn waiting_approval(&self) -> Option<&RequestItem> {
        self.waiting_requests().find(|r| !r.is_question())
    }

    /// Puts the keyboard on a new approval card, once per request, so Enter answers it.
    pub(super) fn focus_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.waiting_approval().and_then(|r| r.request_id.clone());
        if id.is_some() && id != self.focused_request {
            window.focus(&self.respond_focus);
            cx.notify();
        }
        if id.is_none() && self.respond_focus.is_focused(window) {
            window.focus(&self.composer.focus_handle(cx));
        }
        self.focused_request = id;
    }

    pub(super) fn respond_approval(
        &mut self,
        request_id: String,
        decision: &'static str,
        cx: &mut Context<Self>,
    ) {
        let (Some(rpc), Some(thread_id)) = (self.rpc.clone(), self.selected_thread.clone()) else {
            return;
        };
        rpc.dispatch(
            "Answer",
            protocol::respond_approval(&thread_id, &request_id, decision),
        );
        // The card stays until the server says the request is answered; hide it now.
        if let Some(request) = self
            .requests
            .iter_mut()
            .find(|r| r.request_id.as_deref() == Some(request_id.as_str()))
        {
            request.status = "answered".into();
        }
        cx.notify();
    }

    fn answer_waiting(
        &mut self,
        decision: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.waiting_approval().and_then(|r| r.request_id.clone()) else {
            return;
        };
        self.respond_approval(id, decision, cx);
        window.focus(&self.composer.focus_handle(cx));
    }

    pub(super) fn approve_request(
        &mut self,
        _: &ApproveRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_waiting("accept", window, cx);
    }

    pub(super) fn approve_for_session(
        &mut self,
        _: &ApproveForSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_waiting("acceptForSession", window, cx);
    }

    pub(super) fn decline_request(
        &mut self,
        _: &DeclineRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_waiting("decline", window, cx);
    }

    /// Another thread that waits for the user, after the open one in sidebar order.
    pub(super) fn next_waiting_thread(&self) -> Option<String> {
        let order = self.sidebar_order();
        let current = self.selected_thread.as_deref();
        let start = current
            .and_then(|id| order.iter().position(|t| t == id))
            .map(|i| i + 1)
            .unwrap_or(0);
        (0..order.len())
            .map(|k| &order[(start + k) % order.len()])
            .find(|id| {
                Some(id.as_str()) != current
                    && self.threads.get(*id).is_some_and(|t| t.needs_attention())
            })
            .cloned()
    }

    pub(super) fn next_waiting(
        &mut self,
        _: &NextWaiting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.next_waiting_thread() {
            Some(id) => self.select_thread(Some(id), window, cx),
            None => {
                self.notice = Some("No other thread is waiting for you.".into());
                cx.notify();
            }
        }
    }

    /// Records an option for one question, and sends the answers once every question has one.
    pub(super) fn pick_answer(
        &mut self,
        request_id: String,
        question_id: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self
            .requests
            .iter()
            .find(|r| r.request_id.as_deref() == Some(request_id.as_str()))
        else {
            return;
        };
        let total = request.questions.len();
        let picked = self.picked_answers.entry(request_id.clone()).or_default();
        picked.insert(question_id, label);
        if picked.len() >= total {
            let answers = picked.clone();
            self.picked_answers.remove(&request_id);
            if let (Some(rpc), Some(thread_id)) = (self.rpc.clone(), self.selected_thread.clone()) {
                rpc.dispatch(
                    "Answer",
                    protocol::answer_questions(&thread_id, &request_id, &answers),
                );
            }
        }
        cx.notify();
    }

    /// Sends the message box text as the answer to the first unanswered question.
    pub(super) fn answer_with_text(
        &mut self,
        request_id: String,
        question_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).text().trim().to_string();
        if text.is_empty() {
            self.notice = Some("Type the answer in the message box first.".into());
            window.focus(&self.composer.focus_handle(cx));
            cx.notify();
            return;
        }
        self.composer.update(cx, |input, cx| input.set_text("", cx));
        window.focus(&self.composer.focus_handle(cx));
        self.pick_answer(request_id, question_id, text, cx);
    }

    /// What an approval is about: the command or files from the item it guards, else the
    /// agent's reason.
    fn approval_detail(&self, request: &RequestItem) -> (String, Option<String>) {
        let item = request
            .native_item_ref
            .as_ref()
            .filter(|r| !r.is_null())
            .and_then(|r| self.activities.iter().find(|a| &a.native_ref == r));
        let prompt = request.prompt.clone().filter(|p| !p.trim().is_empty());
        match (request.request_kind.as_deref(), item.map(|a| &a.kind)) {
            (_, Some(ActivityKind::Command { command, .. })) => {
                ("Run this command?".into(), Some(command.clone()))
            }
            (_, Some(ActivityKind::FileChange { files })) if !files.is_empty() => (
                "Apply these changes?".into(),
                Some(
                    files
                        .iter()
                        .map(|(_, path)| path.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
            ),
            (Some("command"), _) => ("Run this command?".into(), prompt),
            (Some("file-change") | Some("file_change"), _) => {
                ("Apply these file changes?".into(), prompt)
            }
            _ => ("The agent asks for approval".into(), prompt),
        }
    }

    fn render_approval(
        &self,
        request: &RequestItem,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let code_font = cx.global::<Theme>().code_font.clone();
        let request_id = request.request_id.clone().unwrap_or_default();
        let (question, detail) = self.approval_detail(request);
        // The reason, when the card already shows the command or files.
        let reason = request
            .prompt
            .clone()
            .filter(|r| !r.trim().is_empty() && Some(r) != detail.as_ref());
        let focused = self.respond_focus.is_focused(window);
        let keys = |action: &dyn gpui::Action| {
            if focused {
                keys_for(window, action)
            } else {
                String::new()
            }
        };
        let mut buttons = div().flex().items_center().gap_2();
        for (label, decision, key, primary) in [
            ("Approve", "accept", keys(&ApproveRequest), true),
            (
                "Always this session",
                "acceptForSession",
                keys(&ApproveForSession),
                false,
            ),
            ("Deny", "decline", keys(&DeclineRequest), false),
        ] {
            let rid = request_id.clone();
            let text = if key.is_empty() {
                label.to_string()
            } else {
                format!("{label}  {key}")
            };
            let id = format!("{decision}-{request_id}");
            let button = if primary {
                primary_button(SharedString::from(id), text, p)
            } else {
                dynamic_button(id, text, p)
            };
            buttons = buttons.child(button.on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| {
                    this.respond_approval(rid.clone(), decision, cx);
                    window.focus(&this.composer.focus_handle(cx));
                },
            )));
        }
        buttons = buttons.child(
            div()
                .ml_auto()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_xs()
                .text_color(p.muted)
                .child("or type a message below"),
        );
        div()
            .id("respond-card")
            .key_context("RespondCard")
            .track_focus(&self.respond_focus)
            .px_4()
            .py_3()
            .rounded_xl()
            .border_1()
            .border_color(if focused { p.accent } else { p.border })
            .bg(p.surface)
            .flex()
            .flex_col()
            .gap_2()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                window.focus(&this.respond_focus);
                cx.notify();
            }))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(question))
            .when_some(detail, |el, detail| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(p.background)
                        .text_sm()
                        .when_some(code_font, |el, font| el.font_family(font))
                        .child(detail),
                )
            })
            .when_some(reason, |el, reason| {
                el.child(div().text_sm().text_color(p.muted).child(reason))
            })
            .child(buttons)
            .into_any_element()
    }

    fn render_question(
        &self,
        request: &RequestItem,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let request_id = request.request_id.clone().unwrap_or_default();
        let picked = self.picked_answers.get(&request_id);
        let mut card = div()
            .px_4()
            .py_3()
            .rounded_xl()
            .border_1()
            .border_color(p.accent)
            .bg(p.surface)
            .flex()
            .flex_col()
            .gap_2();
        for question in &request.questions {
            let chosen = picked.and_then(|m| m.get(&question.id)).cloned();
            let mut options = div().flex().flex_wrap().gap_1();
            for option in &question.options {
                let (rid, qid, label) = (
                    request_id.clone(),
                    question.id.clone(),
                    option.label.clone(),
                );
                let selected = chosen.as_deref() == Some(option.label.as_str());
                let text = if option.description.is_empty() || option.description == option.label {
                    option.label.clone()
                } else {
                    format!("{} · {}", option.label, option.description)
                };
                options = options.child(
                    dynamic_button(
                        format!("answer-{}-{}-{}", request_id, question.id, option.label),
                        text,
                        p,
                    )
                    .when(selected, |el| el.bg(p.row_selected))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.pick_answer(rid.clone(), qid.clone(), label.clone(), cx)
                        },
                    )),
                );
            }
            let (rid, qid) = (request_id.clone(), question.id.clone());
            options = options.child(
                dynamic_button(
                    format!("answer-text-{}-{}", request_id, question.id),
                    "Send what I typed below".into(),
                    p,
                )
                .text_color(p.muted)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.answer_with_text(rid.clone(), qid.clone(), window, cx)
                })),
            );
            card = card
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .when(!question.header.is_empty(), |el| {
                            el.child(div().text_color(p.muted).child(question.header.clone()))
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(question.question.clone()),
                        ),
                )
                .child(options);
        }
        card.into_any_element()
    }

    /// The cards for the open thread's waiting requests, above the composer.
    pub(super) fn render_requests(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut cards = div().flex().flex_col().gap_2();
        let mut any = false;
        for request in self.waiting_requests() {
            any = true;
            cards = cards.child(if request.is_question() {
                self.render_question(request, p, cx)
            } else {
                self.render_approval(request, p, window, cx)
            });
        }
        any.then(|| div().px_8().pt_2().child(cards).into_any_element())
    }
}
