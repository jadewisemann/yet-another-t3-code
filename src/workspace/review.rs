//! The review panel (S5): what the open thread changed, as a list of files and the diff of
//! the one picked, with the thread's pull requests above and the next steps below.

use super::*;
use crate::diff_files::{self, DiffRow, ReviewFile};

/// The diff panel: which turns it shows and what the server answered.
pub(super) struct DiffView {
    pub(super) last_turn_only: bool,
    /// The file shown, by its place in the list.
    pub(super) file: usize,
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
    Ready(Rc<Vec<ReviewFile>>),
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

    pub(super) fn toggle_diff(
        &mut self,
        _: &ToggleDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diff.take().is_none() {
            self.diff = Some(DiffView {
                // The turn that just finished is what you usually want to look at.
                last_turn_only: true,
                range: None,
                request_key: None,
                file: 0,
                state: DiffState::Empty,
                scroll: UniformListScrollHandle::new(),
            });
            self.refresh_diff();
            self.pull_requests.for_turn = None;
            self.refresh_pull_requests();
            window.focus(&self.review_focus);
        } else {
            window.focus(&self.composer.focus_handle(cx));
        }
        cx.notify();
    }

    pub(super) fn toggle_diff_scope(
        &mut self,
        _: &ToggleDiffScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.diff {
            Some(diff) => {
                let last = !diff.last_turn_only;
                self.set_diff_scope(last, cx);
            }
            None => self.toggle_diff(&ToggleDiff, window, cx),
        }
    }

    fn set_diff_scope(&mut self, last_turn_only: bool, cx: &mut Context<Self>) {
        if let Some(diff) = &mut self.diff {
            diff.last_turn_only = last_turn_only;
            diff.file = 0;
        }
        self.refresh_diff();
        cx.notify();
    }

    fn pick_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(diff) = &mut self.diff {
            diff.file = index;
            diff.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn step_file(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else { return };
        let DiffState::Ready(files) = &diff.state else {
            return;
        };
        let len = files.len() as isize;
        if len > 0 {
            let next = (diff.file as isize + delta).rem_euclid(len) as usize;
            self.pick_file(next, cx);
        }
    }

    pub(super) fn next_file(&mut self, _: &NextFile, _: &mut Window, cx: &mut Context<Self>) {
        self.step_file(1, cx);
    }

    pub(super) fn previous_file(
        &mut self,
        _: &PreviousFile,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_file(-1, cx);
    }

    /// Asks for the last turn's diff once per finished turn, for the header's +/− count.
    pub(super) fn refresh_change_stats(&mut self) {
        let Some(thread_id) = self.selected_thread.clone() else {
            self.change_stats = None;
            return;
        };
        let turn = self.turns.latest_turn();
        let key = (thread_id.clone(), turn);
        if self.change_stats.as_ref().map(|s| (&s.0, s.1)) == Some((&key.0, key.1)) {
            return;
        }
        self.change_stats = Some((thread_id.clone(), turn, None));
        if turn == 0 {
            return;
        }
        let Some(rpc) = &self.rpc else { return };
        rpc.query(
            format!("stats:{thread_id}:{turn}"),
            protocol::method::GET_TURN_DIFF,
            serde_json::json!({ "threadId": thread_id, "fromTurnCount": turn - 1, "toTurnCount": turn }),
        );
    }

    pub(super) fn on_change_stats(&mut self, key: &str, result: Result<serde_json::Value, String>) {
        let Some((thread_id, turn, stats)) = &mut self.change_stats else {
            return;
        };
        if key != format!("stats:{thread_id}:{turn}") {
            return;
        }
        if let Ok(value) = result {
            let files = diff_files::split_files(&protocol::turn_diff_lines(&value));
            *stats = Some(diff_files::totals(&files));
        }
    }

    /// The header's change count for the open thread's last turn: "+42 −6".
    pub(super) fn change_label(&self) -> Option<String> {
        let (thread_id, _, stats) = self.change_stats.as_ref()?;
        if self.selected_thread.as_deref() != Some(thread_id.as_str()) {
            return None;
        }
        let (added, removed) = (*stats)?;
        Some(match (added, removed) {
            (0, 0) => return None,
            (a, 0) => format!("+{a}"),
            (0, r) => format!("−{r}"),
            (a, r) => format!("+{a} −{r}"),
        })
    }

    pub(super) fn start_review_resize(&mut self, cx: &mut Context<Self>) {
        self.resizing_review = true;
        cx.notify();
    }

    /// Follows the pointer while the panel's edge is dragged.
    pub(super) fn resize_review(
        &mut self,
        x: gpui::Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.resizing_review {
            return;
        }
        let total = f32::from(window.viewport_size().width);
        let width = (total - f32::from(x)).clamp(320., (total - 360.).max(320.));
        self.sidebar_state.review_width = Some(width);
        cx.notify();
    }

    pub(super) fn end_review_resize(&mut self) {
        if self.resizing_review {
            self.resizing_review = false;
            self.sidebar_state.save();
        }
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
        let segment = |id: &'static str, label: String, on: bool, last: bool| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(on, |el| el.bg(p.background).font_weight(FontWeight::MEDIUM))
                .when(!on, |el| el.text_color(p.muted))
                .child(label)
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_diff_scope(last, cx)),
                )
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
                    .flex()
                    .p_0p5()
                    .rounded_lg()
                    .bg(p.row_selected)
                    .child(segment(
                        "scope-turn",
                        if turn > 0 {
                            format!("This turn ({turn})")
                        } else {
                            "This turn".into()
                        },
                        diff.last_turn_only,
                        true,
                    ))
                    .child(segment(
                        "scope-all",
                        "All turns".into(),
                        !diff.last_turn_only,
                        false,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(keys_for(window, &ToggleDiffScope)),
            )
            .child(div().flex_1())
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
                for (i, pr) in self.pull_requests.list.iter().take(3).enumerate() {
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
            DiffState::Empty => placeholder(if diff.last_turn_only {
                "This turn changed no files.".into()
            } else {
                "No file changes.".into()
            }),
            DiffState::Loading => placeholder("Loading…".into()),
            DiffState::Failed(error) => placeholder(format!("Could not load the diff: {error}")),
            DiffState::Ready(files) => self.render_review_files(files, diff, p, &code_font, cx),
        };
        let settled = self.current_thread().is_some_and(|t| t.is_settled());
        let footer = div()
            .px_4()
            .py_2()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(p.border)
            .child(
                dynamic_button(
                    "review-terminal".into(),
                    with_keys("Terminal".into(), keys_for(window, &ToggleTerminal)),
                    p,
                )
                .text_sm()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_terminal(&ToggleTerminal, window, cx)
                })),
            )
            .when(!self.pull_requests.list.is_empty(), |el| {
                el.child(
                    dynamic_button(
                        "review-pr".into(),
                        with_keys("Open PR".into(), keys_for(window, &OpenPullRequest)),
                        p,
                    )
                    .text_sm()
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.open_pull_request(&OpenPullRequest, window, cx)
                        },
                    )),
                )
            })
            .child(div().flex_1())
            .when(self.current_thread().is_some(), |el| {
                el.child(
                    primary_button(
                        "review-settle",
                        with_keys(
                            if settled {
                                "Move back from Settled"
                            } else {
                                "Settle"
                            }
                            .into(),
                            keys_for(window, &ToggleSettled),
                        ),
                        p,
                    )
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.toggle_settled(&ToggleSettled, window, cx)
                        },
                    )),
                )
            });
        let width = self.sidebar_state.review_width.unwrap_or(520.);
        div()
            .id("review-panel")
            .key_context("ReviewPanel")
            .track_focus(&self.review_focus)
            .on_action(cx.listener(Self::next_file))
            .on_action(cx.listener(Self::previous_file))
            .w(px(width))
            .flex_none()
            .overflow_hidden()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(p.border)
            .bg(p.background)
            .child(header)
            .children(pr_strip)
            .child(body)
            .child(footer)
            // The left edge drags to resize the panel.
            .child(
                div()
                    .id("review-resize")
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(5.))
                    .cursor_col_resize()
                    .hover(|s| s.bg(p.border))
                    .when(self.resizing_review, |el| el.bg(p.accent))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.start_review_resize(cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                window.focus(&this.review_focus);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The file list, then the picked file's diff with line numbers.
    fn render_review_files(
        &self,
        files: &Rc<Vec<ReviewFile>>,
        diff: &DiffView,
        p: Palette,
        code_font: &Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = diff.file.min(files.len().saturating_sub(1));
        let (added, removed) = diff_files::totals(files);
        let mut list = div()
            .id("review-files")
            .max_h(px(220.))
            .overflow_y_scroll()
            .py_1()
            .flex()
            .flex_col()
            .text_sm();
        let mut workspace: Option<&String> = None;
        for (i, file) in files.iter().enumerate() {
            if file.workspace.as_ref() != workspace {
                workspace = file.workspace.as_ref();
                if let Some(label) = workspace {
                    list = list.child(
                        div()
                            .px_4()
                            .pt_1p5()
                            .pb_0p5()
                            .text_xs()
                            .text_color(p.muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label.clone()),
                    );
                }
            }
            let (dir, name) = match file.path.rsplit_once('/') {
                Some((dir, name)) => (format!("{dir}/"), name.to_string()),
                None => (String::new(), file.path.clone()),
            };
            list = list.child(
                div()
                    .id(("review-file", i))
                    .mx_2()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .flex()
                    .gap_2()
                    .cursor_pointer()
                    .when(i == selected, |el| el.bg(p.row_selected))
                    .when(i != selected, |el| el.hover(|s| s.bg(p.row_hover)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(div().text_color(p.muted).child(dir))
                            .child(name),
                    )
                    .when(file.added > 0, |el| {
                        el.child(div().text_color(p.added).child(format!("+{}", file.added)))
                    })
                    .when(file.removed > 0, |el| {
                        el.child(
                            div()
                                .text_color(p.removed)
                                .child(format!("−{}", file.removed)),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.review_focus);
                        this.pick_file(i, cx);
                    })),
            );
        }
        let summary = div()
            .px_4()
            .py_1p5()
            .flex()
            .gap_2()
            .text_xs()
            .text_color(p.muted)
            .border_b_1()
            .border_color(p.border)
            .child(format!(
                "{} {}",
                files.len(),
                if files.len() == 1 { "file" } else { "files" }
            ))
            .when(added > 0, |el| {
                el.child(div().text_color(p.added).child(format!("+{added}")))
            })
            .when(removed > 0, |el| {
                el.child(div().text_color(p.removed).child(format!("−{removed}")))
            })
            .child(div().flex_1())
            .child("J / K next and previous file");
        let rows: Rc<Vec<DiffRow>> = Rc::new(
            files
                .get(selected)
                .map(|f| f.rows.clone())
                .unwrap_or_default(),
        );
        let path = files
            .get(selected)
            .map(|f| f.path.clone())
            .unwrap_or_default();
        let added_bg = p.added.opacity(0.12);
        let removed_bg = p.removed.opacity(0.12);
        let number = move |n: Option<u32>| {
            div()
                .w(px(40.))
                .flex_none()
                .pr_2()
                .flex()
                .justify_end()
                .text_color(p.muted)
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        let diff_view = uniform_list("diff-lines", rows.len(), move |range, _, _| {
            range
                .map(|i| {
                    let row = &rows[i];
                    let line = div().w_full().flex().whitespace_nowrap();
                    match row.kind {
                        DiffLineKind::Hunk => line
                            .bg(p.surface)
                            .text_color(p.muted)
                            .child(div().w(px(80.)).flex_none())
                            .child(row.text.clone()),
                        _ => {
                            let (bg, color) = match row.kind {
                                DiffLineKind::Added => (Some(added_bg), Some(p.added)),
                                DiffLineKind::Removed => (Some(removed_bg), Some(p.removed)),
                                _ => (None, None),
                            };
                            line.when_some(bg, |el, bg| el.bg(bg))
                                .child(number(row.old))
                                .child(number(row.new))
                                .child(
                                    div()
                                        .pl_1()
                                        .when_some(color, |el, c| el.text_color(c))
                                        .child(row.text.clone()),
                                )
                        }
                    }
                })
                .collect()
        })
        .track_scroll(diff.scroll.clone())
        .flex_1()
        .text_sm()
        .when_some(code_font.clone(), |el, font| el.font_family(font));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(summary)
            .child(list)
            .child(
                div()
                    .px_4()
                    .py_1p5()
                    .border_t_1()
                    .border_b_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(path),
            )
            .child(diff_view)
            .into_any_element()
    }
}
