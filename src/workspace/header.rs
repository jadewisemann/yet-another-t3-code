use super::*;

impl Workspace {
    pub(super) fn rename_thread(
        &mut self,
        _: &RenameThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self.current_thread().map(|t| t.title.clone()) else {
            return;
        };
        self.renaming = true;
        self.choosing_section = false;
        self.rename_input.update(cx, |input, cx| {
            input.set_text(title, cx);
            input.select_all_text(cx);
        });
        window.focus(&self.rename_input.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.rename_input.read(cx).text().trim().to_string();
        let thread_id = self.selected_thread.clone();
        self.renaming = false;
        if let (Some(thread_id), Some(rpc)) = (thread_id, self.rpc.clone())
            && !title.is_empty()
            && let Some(thread) = self.threads.get_mut(&thread_id)
            && thread.title != title
        {
            // Show the new name now; the server's thread.updated confirms it.
            thread.title = title.clone();
            rpc.dispatch("Rename", protocol::rename_thread(&thread_id, &title));
        }
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = false;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn stop_thread(&mut self, _: &StopThread, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(thread), Some(rpc)) = (self.current_thread(), &self.rpc)
            && thread.is_working()
        {
            rpc.dispatch("Stop", protocol::stop_thread(&thread.id));
            self.notice = Some("Stopping…".into());
            cx.notify();
        }
    }

    pub(super) fn archive_thread(
        &mut self,
        _: &ArchiveThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread_id) = self.selected_thread.clone() else {
            return;
        };
        let Some(rpc) = self.rpc.clone() else { return };
        let next = self.neighbor_of(&thread_id);
        rpc.dispatch("Archive", protocol::archive_thread(&thread_id));
        self.threads.remove(&thread_id);
        self.select_thread(next, window, cx);
    }

    /// Redraws the header once a second while the open thread runs.
    pub(super) fn sync_ticker(&mut self, cx: &mut Context<Self>) {
        let working = self.current_thread().is_some_and(|t| t.is_working());
        if !working {
            self._ticker = None;
        } else if self._ticker.is_none() {
            self._ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    pub(super) fn render_header(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread = self.current_thread();
        let project_title = self
            .current_project_id()
            .and_then(|id| self.projects.iter().find(|p| p.id == id))
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let title: AnyElement = if self.choosing_section {
            let suggestions = self.section_suggestions(cx);
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(320.))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(p.accent)
                        .bg(p.surface)
                        .child(self.section_input.clone()),
                )
                .children(
                    suggestions
                        .into_iter()
                        .take(5)
                        .enumerate()
                        .map(|(i, name)| {
                            let pick = name.clone();
                            dynamic_button(format!("section-pick-{i}"), name, p).on_click(
                                cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.section_input
                                        .update(cx, |input, cx| input.set_text(pick.clone(), cx));
                                    this.commit_section(window, cx);
                                }),
                            )
                        }),
                )
                .into_any_element()
        } else if self.renaming {
            div()
                .w(px(420.))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(p.accent)
                .bg(p.surface)
                .child(self.rename_input.clone())
                .into_any_element()
        } else {
            let text = match thread {
                Some(thread) if !thread.title.is_empty() => thread.title.clone(),
                Some(_) => "Untitled".into(),
                None => "New thread".into(),
            };
            div()
                .id("thread-title")
                .font_weight(FontWeight::SEMIBOLD)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .cursor_pointer()
                .child(text)
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        this.rename_thread(&RenameThread, window, cx);
                    }
                }))
                .into_any_element()
        };
        let working = thread.is_some_and(|t| t.is_working());
        let attention = thread.is_some_and(|t| t.needs_attention());
        let editing = self.renaming || self.choosing_section;
        // How long the run in progress has gone on.
        let elapsed = thread
            .filter(|t| t.is_working())
            .and_then(|t| t.activity_run_started_at.as_deref())
            .and_then(crate::activity::parse_time)
            .map(|start| {
                format!(
                    " · {}",
                    crate::activity::format_duration(crate::activity::now_seconds() - start)
                )
            })
            .unwrap_or_default();
        let section_label = thread.map(|t| match (&t.section, t.is_settled()) {
            (_, true) => "Settled".to_string(),
            (Some(name), false) if !name.trim().is_empty() => name.clone(),
            _ => "No section".to_string(),
        });
        let pr_buttons: Vec<AnyElement> = if thread.is_some() && !editing {
            self.pull_requests
                .list
                .iter()
                .take(1)
                .enumerate()
                .map(|(i, pr)| {
                    let url = pr.url.clone();
                    let label = if i == 0 {
                        format!(
                            "{}  {}",
                            pr.label(),
                            window.keystroke_text_for(&OpenPullRequest)
                        )
                    } else {
                        pr.label()
                    };
                    dynamic_button(format!("pr-{i}"), label, p)
                        .when(pr.state == "OPEN", |el| el.text_color(p.accent))
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };
        div()
            .h(px(52.))
            .px_5()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(p.border)
            .child(div().text_color(p.muted).text_sm().child(project_title))
            .child(div().text_color(p.muted).child("/"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .overflow_hidden()
                    .child(title),
            )
            .when_some(section_label.filter(|_| !editing), |el, label| {
                el.child(
                    dynamic_button(
                        "section".into(),
                        format!("{label}  {}", window.keystroke_text_for(&MoveToSection)),
                        p,
                    )
                    .text_color(p.muted)
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.move_to_section(&MoveToSection, window, cx)
                        },
                    )),
                )
            })
            .children(pr_buttons)
            .when(attention, |el| {
                el.child(chip(&format!("Waiting for you{elapsed}"), p.danger, p))
            })
            .when(working && !attention, |el| {
                el.child(chip(&format!("Working{elapsed}"), p.working, p))
            })
            // With the changes panel open there is little room: F2 and the panel's own
            // Close button cover these two.
            .when(thread.is_some() && !editing && self.diff.is_none(), |el| {
                el.child(
                    button(
                        "rename",
                        format!("Rename  {}", window.keystroke_text_for(&RenameThread)),
                        p,
                    )
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.rename_thread(&RenameThread, window, cx)
                        },
                    )),
                )
            })
            .when(thread.is_some() && !editing && self.diff.is_none(), |el| {
                el.child(
                    dynamic_button(
                        "diff".into(),
                        with_keys(
                            match self.change_label() {
                                Some(stats) => format!("Changes {stats}"),
                                None => "Changes".into(),
                            },
                            window.keystroke_text_for(&ToggleDiff),
                        ),
                        p,
                    )
                    .when(self.change_label().is_some(), |el| el.text_color(p.accent))
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.toggle_diff(&ToggleDiff, window, cx)
                        },
                    )),
                )
            })
            .when(working, |el| {
                el.child(
                    button(
                        "stop",
                        format!("Stop  {}", window.keystroke_text_for(&StopThread)),
                        p,
                    )
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.stop_thread(&StopThread, window, cx)
                        },
                    )),
                )
            })
            .into_any_element()
    }
}
