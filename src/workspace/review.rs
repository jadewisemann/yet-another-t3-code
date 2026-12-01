use super::*;

/// The diff panel: which turns it shows and what the server answered.
pub(super) struct DiffView {
    pub(super) last_turn_only: bool,
    /// The thread and turn range the current answer is for, as (thread, from, to).
    pub(super) range: Option<(String, u64, u64)>,
    /// The query in flight; answers to older queries are dropped.
    pub(super) request_key: Option<String>,
    pub(super) state: DiffState,
    pub(super) scroll: UniformListScrollHandle,
}

/// The pull requests of the open thread's branches, as the server last listed them.
#[derive(Default)]
pub(super) struct PullRequests {
    /// The thread and latest turn the list is for, so it is asked again after each turn.
    pub(super) for_turn: Option<(String, u64)>,
    pub(super) request_key: Option<String>,
    pub(super) list: Vec<PullRequest>,
    pub(super) error: Option<String>,
}

pub(super) enum DiffState {
    Empty,
    Loading,
    Ready(Rc<Vec<(DiffLineKind, SharedString)>>),
    Failed(String),
}

impl Workspace {
    /// Asks for the diff the panel should show, unless it already has it.
    pub(super) fn refresh_diff(&mut self) {
        let Some(diff) = &mut self.diff else { return };
        let Some(thread_id) = self.selected_thread.clone() else {
            diff.range = None;
            diff.request_key = None;
            diff.state = DiffState::Empty;
            return;
        };
        let to = self.turns.latest_turn();
        let from = if diff.last_turn_only {
            to.saturating_sub(1)
        } else {
            0
        };
        let range = (thread_id.clone(), from, to);
        if diff.range.as_ref() == Some(&range) {
            return;
        }
        diff.range = Some(range);
        if to == 0 {
            diff.request_key = None;
            diff.state = DiffState::Empty;
            return;
        }
        let Some(rpc) = &self.rpc else { return };
        self.next_query += 1;
        let key = format!("diff:{}", self.next_query);
        rpc.query(
            key.clone(),
            protocol::method::GET_TURN_DIFF,
            serde_json::json!({ "threadId": thread_id, "fromTurnCount": from, "toTurnCount": to }),
        );
        diff.request_key = Some(key);
        if !matches!(diff.state, DiffState::Ready(_)) {
            diff.state = DiffState::Loading;
        }
    }

    /// Asks for the open thread's pull requests once per finished turn.
    pub(super) fn refresh_pull_requests(&mut self) {
        let Some(thread_id) = self.selected_thread.clone() else {
            self.pull_requests = PullRequests::default();
            return;
        };
        let for_turn = (thread_id.clone(), self.turns.latest_turn());
        if self.pull_requests.for_turn.as_ref() == Some(&for_turn) {
            return;
        }
        if self
            .pull_requests
            .for_turn
            .as_ref()
            .is_some_and(|(t, _)| *t != thread_id)
        {
            self.pull_requests.list.clear();
            self.pull_requests.error = None;
        }
        self.pull_requests.for_turn = Some(for_turn);
        let Some(rpc) = &self.rpc else { return };
        self.next_query += 1;
        let key = format!("prs:{}", self.next_query);
        rpc.query(
            key.clone(),
            protocol::method::GET_THREAD_PULL_REQUESTS,
            serde_json::json!({ "threadId": thread_id }),
        );
        self.pull_requests.request_key = Some(key);
    }

    pub(super) fn on_pull_requests(
        &mut self,
        key: &str,
        result: Result<serde_json::Value, String>,
    ) {
        if self.pull_requests.request_key.as_deref() != Some(key) {
            return;
        }
        self.pull_requests.request_key = None;
        match result {
            Ok(value) => {
                let (list, error) = protocol::pull_requests_from(&value);
                self.pull_requests.list = list;
                self.pull_requests.error = error;
            }
            // A server without the method (T3 Code itself) has no pull request list.
            Err(_) => {
                self.pull_requests.list.clear();
                self.pull_requests.error = None;
            }
        }
    }

    pub(super) fn open_pull_request(
        &mut self,
        _: &OpenPullRequest,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.pull_requests.list.first() {
            Some(pr) => cx.open_url(&pr.url),
            None => {
                self.notice = Some(match &self.pull_requests.error {
                    Some(error) => format!("No pull request found: {error}"),
                    None => "No pull request for this thread's branches yet.".into(),
                });
                // Look again; the agent may have just opened one.
                self.pull_requests.for_turn = None;
                self.refresh_pull_requests();
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_diff(&mut self, _: &ToggleDiff, _: &mut Window, cx: &mut Context<Self>) {
        if self.diff.take().is_none() {
            self.diff = Some(DiffView {
                // The turn that just finished is what you usually want to look at.
                last_turn_only: true,
                range: None,
                request_key: None,
                state: DiffState::Empty,
                scroll: UniformListScrollHandle::new(),
            });
            self.refresh_diff();
            self.pull_requests.for_turn = None;
            self.refresh_pull_requests();
        }
        cx.notify();
    }

    pub(super) fn toggle_diff_scope(
        &mut self,
        _: &ToggleDiffScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &mut self.diff {
            Some(diff) => diff.last_turn_only = !diff.last_turn_only,
            None => return self.toggle_diff(&ToggleDiff, window, cx),
        }
        self.refresh_diff();
        cx.notify();
    }

    pub(super) fn render_diff(
        &self,
        diff: &DiffView,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let code_font = cx.global::<Theme>().code_font.clone();
        let turn = diff.range.as_ref().map(|(_, _, to)| *to).unwrap_or(0);
        let caption = match (diff.last_turn_only, turn) {
            (_, 0) => "No turns yet".to_string(),
            (true, n) => format!("This turn ({n})"),
            (false, 1) => "Turn 1".to_string(),
            (false, n) => format!("Turns 1–{n}"),
        };
        let scope_label = if diff.last_turn_only {
            "Show all turns"
        } else {
            "Show last turn"
        };
        let header = div()
            .h(px(44.))
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(p.border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Changes"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_sm()
                    .text_color(p.muted)
                    .child(caption),
            )
            .child(
                button(
                    "diff-scope",
                    format!(
                        "{scope_label}  {}",
                        window.keystroke_text_for(&ToggleDiffScope)
                    ),
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_diff_scope(&ToggleDiffScope, window, cx)
                })),
            )
            .child(
                button("diff-close", "Close".into(), p).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.toggle_diff(&ToggleDiff, window, cx),
                )),
            );
        let pr_strip = (!self.pull_requests.list.is_empty() || self.pull_requests.error.is_some())
            .then(|| {
                let mut strip = div()
                    .px_4()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(p.border)
                    .text_sm();
                for (i, pr) in self.pull_requests.list.iter().take(5).enumerate() {
                    let url = pr.url.clone();
                    strip = strip.child(
                        div()
                            .id(SharedString::from(format!("diff-pr-{i}")))
                            .flex()
                            .gap_2()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.row_hover))
                            .child(
                                div()
                                    .text_color(if pr.state == "OPEN" {
                                        p.accent
                                    } else {
                                        p.muted
                                    })
                                    .child(pr.label()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(pr.title.clone()),
                            )
                            .on_click(
                                cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)),
                            ),
                    );
                }
                if self.pull_requests.list.is_empty()
                    && let Some(error) = &self.pull_requests.error
                {
                    strip = strip.child(
                        div()
                            .text_color(p.muted)
                            .child(format!("Pull requests: {error}")),
                    );
                }
                strip
            });
        let placeholder = |text: String| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_color(p.muted)
                .child(text)
                .into_any_element()
        };
        let body = match &diff.state {
            DiffState::Empty if self.selected_thread.is_none() => {
                placeholder("Open a thread to see its changes.".into())
            }
            DiffState::Empty => placeholder("No file changes.".into()),
            DiffState::Loading => placeholder("Loading…".into()),
            DiffState::Failed(error) => placeholder(format!("Could not load the diff: {error}")),
            DiffState::Ready(lines) => {
                let lines = lines.clone();
                uniform_list("diff-lines", lines.len(), move |range, _, _| {
                    range
                        .map(|i| {
                            let (kind, text) = &lines[i];
                            let text = match kind {
                                DiffLineKind::File => {
                                    SharedString::from(protocol::diff_file_path(text).to_string())
                                }
                                _ => text.clone(),
                            };
                            let row = div().px_4().whitespace_nowrap().child(text);
                            match kind {
                                DiffLineKind::Workspace => row
                                    .mt_2()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(p.border)
                                    .text_color(p.accent)
                                    .font_weight(FontWeight::SEMIBOLD),
                                DiffLineKind::File => {
                                    row.bg(p.surface).font_weight(FontWeight::SEMIBOLD)
                                }
                                DiffLineKind::Meta => row.text_color(p.muted),
                                DiffLineKind::Hunk => row.text_color(p.accent),
                                DiffLineKind::Added => row.text_color(p.added),
                                DiffLineKind::Removed => row.text_color(p.removed),
                                DiffLineKind::Context => row,
                            }
                        })
                        .collect()
                })
                .track_scroll(diff.scroll.clone())
                .flex_1()
                .py_2()
                .text_sm()
                .when_some(code_font, |el, font| el.font_family(font))
                .into_any_element()
            }
        };
        div()
            .w(gpui::relative(0.45))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(p.border)
            .bg(p.background)
            .child(header)
            .children(pr_strip)
            .child(body)
            .into_any_element()
    }
}
