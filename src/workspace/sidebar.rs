use super::*;

/// A sidebar section and its threads, in display order.
pub(super) type Section<'a> = (SectionKey, Vec<&'a ThreadShell>);

/// Which sidebar sections are folded, saved in `sidebar.json`. Settled sections start folded.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SidebarState {
    /// `<project id>\n<section id>` of folded named and unsorted sections.
    #[serde(default)]
    pub(super) collapsed: HashSet<String>,
    /// Projects whose settled section is unfolded.
    #[serde(default)]
    pub(super) settled_open: HashSet<String>,
    /// The review panel's width, once the user dragged it.
    #[serde(default)]
    pub(super) review_width: Option<f32>,
}

impl SidebarState {
    pub(super) fn load() -> Self {
        std::fs::read_to_string(config::config_file("sidebar.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(super) fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::create_dir_all(config::config_dir());
            let _ = std::fs::write(config::config_file("sidebar.json"), text);
        }
    }

    pub(super) fn is_folded(&self, project_id: &str, key: &SectionKey) -> bool {
        match key {
            SectionKey::Settled => !self.settled_open.contains(project_id),
            _ => self
                .collapsed
                .contains(&format!("{project_id}\n{}", key.id())),
        }
    }

    pub(super) fn toggle(&mut self, project_id: &str, key: &SectionKey) {
        match key {
            SectionKey::Settled => {
                if !self.settled_open.remove(project_id) {
                    self.settled_open.insert(project_id.to_string());
                }
            }
            _ => {
                let id = format!("{project_id}\n{}", key.id());
                if !self.collapsed.remove(&id) {
                    self.collapsed.insert(id);
                }
            }
        }
        self.save();
    }
}

impl Workspace {
    /// Projects with their sections of listed threads, newest activity first, in sidebar
    /// order.
    pub(super) fn sidebar_groups(&self) -> Vec<(&ProjectShell, Vec<Section<'_>>)> {
        self.projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .map(|project| {
                let mut threads: Vec<&ThreadShell> = self
                    .threads
                    .values()
                    .filter(|t| t.project_id == project.id && t.is_listed())
                    .collect();
                threads.sort_by(|a, b| {
                    b.pinned_at
                        .is_some()
                        .cmp(&a.pinned_at.is_some())
                        .then_with(|| b.sort_key().cmp(a.sort_key()))
                });
                (project, protocol::sections_of(threads))
            })
            .collect()
    }

    /// The threads next/previous step through: those in unfolded sections, plus the open one.
    pub(super) fn sidebar_order(&self) -> Vec<String> {
        let selected = self.selected_thread.as_deref();
        self.sidebar_groups()
            .into_iter()
            .flat_map(|(project, sections)| {
                let folded: Vec<bool> = sections
                    .iter()
                    .map(|(key, _)| self.sidebar_state.is_folded(&project.id, key))
                    .collect();
                sections
                    .into_iter()
                    .zip(folded)
                    .flat_map(move |((_, threads), folded)| {
                        threads
                            .into_iter()
                            .filter(move |t| !folded || Some(t.id.as_str()) == selected)
                            .map(|t| t.id.clone())
                    })
            })
            .collect()
    }

    /// The section the open thread is listed under.
    pub(super) fn current_section(&self) -> Option<(String, SectionKey)> {
        let thread = self.current_thread()?;
        let key = if thread.is_settled() {
            SectionKey::Settled
        } else {
            match thread.section.as_deref().map(str::trim) {
                Some(name) if !name.is_empty() => SectionKey::Named(name.to_string()),
                _ => SectionKey::Unsorted,
            }
        };
        Some((thread.project_id.clone(), key))
    }

    pub(super) fn toggle_section(
        &mut self,
        _: &ToggleSection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((project_id, key)) = self.current_section() {
            self.sidebar_state.toggle(&project_id, &key);
            cx.notify();
        }
    }

    pub(super) fn toggle_settled_section(
        &mut self,
        _: &ToggleSettledSection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project_id) = self.current_project_id() {
            self.sidebar_state.toggle(&project_id, &SectionKey::Settled);
            cx.notify();
        }
    }

    /// The thread after (or else before) `thread_id` in the sidebar, to open when it leaves
    /// the list.
    pub(super) fn neighbor_of(&self, thread_id: &str) -> Option<String> {
        let order = self.sidebar_order();
        order
            .iter()
            .position(|id| id == thread_id)
            .and_then(|i| {
                order
                    .get(i + 1)
                    .or_else(|| i.checked_sub(1).and_then(|j| order.get(j)))
            })
            .cloned()
    }

    /// Settles the open thread, or brings a settled one back. Nothing settles by itself.
    pub(super) fn toggle_settled(
        &mut self,
        _: &ToggleSettled,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread_id) = self.selected_thread.clone() else {
            return;
        };
        let Some(rpc) = self.rpc.clone() else { return };
        let Some(settled) = self.threads.get(&thread_id).map(|t| t.is_settled()) else {
            return;
        };
        if settled {
            rpc.dispatch("Unsettle", protocol::unsettle_thread(&thread_id));
            if let Some(thread) = self.threads.get_mut(&thread_id) {
                thread.settled_at = None;
            }
            self.notice = Some("Moved back from Settled.".into());
            cx.notify();
            return;
        }
        let next = self.neighbor_of(&thread_id);
        rpc.dispatch("Settle", protocol::settle_thread(&thread_id));
        if let Some(thread) = self.threads.get_mut(&thread_id) {
            thread.settled_at = Some(protocol::iso_now());
        }
        self.notice = Some(format!(
            "Settled. {} brings it back.",
            window.keystroke_text_for(&ToggleSettled)
        ));
        // Like archiving, settling moves on to the next thread unless the settled list shows.
        let project_open = self
            .current_thread()
            .is_some_and(|t| self.sidebar_state.settled_open.contains(&t.project_id));
        if !project_open && next.is_some() {
            self.select_thread(next, window, cx);
        }
        cx.notify();
    }

    pub(super) fn move_to_section(
        &mut self,
        _: &MoveToSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(section) = self
            .current_thread()
            .map(|t| t.section.clone().unwrap_or_default())
        else {
            return;
        };
        self.renaming = false;
        self.choosing_section = true;
        self.section_input.update(cx, |input, cx| {
            input.set_text(section, cx);
            input.select_all_text(cx);
        });
        window.focus(&self.section_input.focus_handle(cx));
        cx.notify();
    }

    /// Section names of the open thread's project that start with what is typed.
    pub(super) fn section_suggestions(&self, cx: &App) -> Vec<String> {
        let Some(project_id) = self.current_thread().map(|t| t.project_id.clone()) else {
            return Vec::new();
        };
        let typed = self.section_input.read(cx).text().trim().to_lowercase();
        protocol::section_names(
            self.threads
                .values()
                .filter(|t| t.project_id == project_id && t.is_listed()),
        )
        .into_iter()
        .filter(|name| name.to_lowercase().starts_with(&typed))
        .collect()
    }

    pub(super) fn complete_section(&mut self, cx: &mut Context<Self>) {
        let typed = self.section_input.read(cx).text().trim().to_string();
        let suggestions = self.section_suggestions(cx);
        // Tab again moves on to the next match.
        let next = match suggestions.iter().position(|s| *s == typed) {
            Some(i) => suggestions.get(i + 1).or(suggestions.first()),
            None => suggestions.first(),
        };
        if let Some(name) = next.cloned() {
            self.section_input
                .update(cx, |input, cx| input.set_text(name, cx));
        }
        cx.notify();
    }

    pub(super) fn commit_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.section_input.read(cx).text().trim().to_string();
        self.choosing_section = false;
        // An existing section keeps its spelling: "reviews" files into "Reviews".
        let name = self
            .section_suggestions(cx)
            .into_iter()
            .find(|s| s.to_lowercase() == typed.to_lowercase())
            .unwrap_or(typed);
        let section = (!name.is_empty()).then_some(name);
        if let (Some(thread_id), Some(rpc)) = (self.selected_thread.clone(), self.rpc.clone())
            && let Some(thread) = self.threads.get_mut(&thread_id)
            && thread.section != section
        {
            thread.section = section.clone();
            rpc.dispatch(
                "Move to section",
                protocol::set_thread_section(&thread_id, section.as_deref()),
            );
            self.notice = Some(match &section {
                Some(name) => format!("Moved to {name}."),
                None => "Took the thread out of its section.".into(),
            });
            // Show where it went.
            if let Some(name) = section {
                let key = SectionKey::Named(name);
                let project_id = thread.project_id.clone();
                if self.sidebar_state.is_folded(&project_id, &key) {
                    self.sidebar_state.toggle(&project_id, &key);
                }
            }
        }
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn cancel_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing_section = false;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn add_project(
        &mut self,
        _: &AddProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rpc.is_none() {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let Some(rpc) = this.rpc.clone() else { return };
                let project_id = protocol::new_id();
                rpc.mutate_project(protocol::create_project(&project_id, &path));
                this.new_thread_in(project_id, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn new_thread_in(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_thread(None, window, cx);
        self.draft_project = Some(project_id);
        cx.notify();
    }

    pub(super) fn step_thread(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.sidebar_order();
        if order.is_empty() {
            return;
        }
        let current = self
            .selected_thread
            .as_ref()
            .and_then(|id| order.iter().position(|t| t == id));
        let next = match current {
            Some(index) => (index as isize + delta).rem_euclid(order.len() as isize) as usize,
            None if delta > 0 => 0,
            None => order.len() - 1,
        };
        self.select_thread(Some(order[next].clone()), window, cx);
    }

    pub(super) fn next_thread(
        &mut self,
        _: &NextThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_thread(1, window, cx);
    }

    pub(super) fn previous_thread(
        &mut self,
        _: &PreviousThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_thread(-1, window, cx);
    }

    pub(super) fn toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    pub(super) fn render_sidebar(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let groups = self.sidebar_groups();
        let new_thread_keys = window.keystroke_text_for(&NewThread);
        let mut list = div()
            .id("sidebar-list")
            .flex_1()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .flex()
            .flex_col()
            .gap_0p5();
        if groups.is_empty() && self.shell_synced {
            list = list.child(
                div()
                    .mt_3()
                    .px_2()
                    .text_sm()
                    .text_color(p.muted)
                    .child(format!(
                        "No projects yet. Add a folder with Add ({}).",
                        window.keystroke_text_for(&AddProject)
                    )),
            );
        }
        for (project, sections) in groups {
            let project_id = project.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("project-{}", project.id)))
                    .mt_3()
                    .mb_1()
                    .px_2()
                    .flex()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.muted)
                    .child(project.title.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("new-in-{}", project.id)))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.row_hover))
                            .child("+")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.new_thread_in(project_id.clone(), window, cx)
                            })),
                    ),
            );
            for (key, threads) in sections {
                let folded = self.sidebar_state.is_folded(&project.id, &key);
                if key != SectionKey::Unsorted {
                    let label = match &key {
                        SectionKey::Named(name) => name.clone(),
                        SectionKey::Settled => "Settled".to_string(),
                        SectionKey::Unsorted => String::new(),
                    };
                    let toggle_project = project.id.clone();
                    let toggle_key = key.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!(
                                "section-{}-{}",
                                project.id,
                                key.id()
                            )))
                            .mt_1()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(p.muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.row_hover))
                            .child(if folded { "▸" } else { "▾" })
                            .child(div().flex_1().overflow_hidden().child(label))
                            .child(threads.len().to_string())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.sidebar_state.toggle(&toggle_project, &toggle_key);
                                cx.notify();
                            })),
                    );
                }
                for thread in threads {
                    let selected = self.selected_thread.as_deref() == Some(thread.id.as_str());
                    if folded && !selected {
                        continue;
                    }
                    let settled = thread.is_settled();

                    let thread_id = thread.id.clone();
                    let menu_id = thread.id.clone();
                    let state = thread.state(self.seen_runs.get(&thread.id).map(String::as_str));
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("thread-{}", thread.id)))
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .when(selected, |el| el.bg(p.row_selected))
                            .when(settled, |el| el.text_color(p.muted))
                            .when(!selected, |el| el.hover(|s| s.bg(p.row_hover)))
                            .child(status_icon(state, p))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .when(state == ThreadState::Unread, |el| {
                                        el.font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .child(if thread.title.is_empty() {
                                        "Untitled".to_string()
                                    } else {
                                        thread.title.clone()
                                    }),
                            )
                            .when(state == ThreadState::NeedsYou && !selected, |el| {
                                el.child(
                                    div()
                                        .px_1p5()
                                        .rounded_full()
                                        .text_xs()
                                        .bg(p.danger)
                                        .text_color(p.background)
                                        .child("needs you"),
                                )
                            })
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    this.thread_menu = Some((menu_id.clone(), event.position));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                this.select_thread(Some(thread_id.clone()), window, cx);
                                if event.click_count() >= 2 {
                                    this.rename_thread(&RenameThread, window, cx);
                                }
                            })),
                    );
                }
            }
        }

        let waiting = self
            .threads
            .values()
            .filter(|t| {
                t.is_listed()
                    && t.needs_attention()
                    && self.selected_thread.as_deref() != Some(t.id.as_str())
            })
            .count();
        let status = match &self.status {
            Status::Connected if self.shell_synced => "Connected".to_string(),
            Status::Connected | Status::Connecting => "Connecting…".to_string(),
            Status::Disconnected(reason) => format!("Reconnecting ({reason})"),
            Status::Pairing | Status::PairingLocal => "Pairing…".to_string(),
            Status::NeedsPairing(_) => "Not paired".to_string(),
        };

        div()
            .w(px(272.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_2()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Projects"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("add-project")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(p.border)
                                    .hover(|s| s.bg(p.row_hover))
                                    .child("Add")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.add_project(&AddProject, window, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .id("new-thread")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(p.border)
                                    .hover(|s| s.bg(p.row_hover))
                                    .child(format!("New  {new_thread_keys}"))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.new_thread(&NewThread, window, cx)
                                    })),
                            ),
                    ),
            )
            .child(list)
            .child(
                div()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.muted)
                    .flex()
                    .justify_between()
                    .gap_2()
                    .map(|el| {
                        if waiting > 0 && self.status == Status::Connected {
                            el.child(
                                div()
                                    .id("next-waiting")
                                    .cursor_pointer()
                                    .text_color(p.danger)
                                    .child(format!(
                                        "● {waiting} {} you  {}",
                                        if waiting == 1 { "needs" } else { "need" },
                                        window.keystroke_text_for(&NextWaiting)
                                    ))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.next_waiting(&NextWaiting, window, cx)
                                    })),
                            )
                        } else {
                            el.child(status)
                        }
                    })
                    .when(waiting == 0, |el| {
                        el.child(
                            div()
                                .id("shortcuts")
                                .cursor_pointer()
                                .child(format!(
                                    "Shortcuts {}",
                                    window.keystroke_text_for(&ToggleShortcuts)
                                ))
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.toggle_shortcuts(&ToggleShortcuts, window, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Workspace {
    /// Runs a thread command from the right-click menu on that thread.
    fn thread_menu_run(
        &mut self,
        thread_id: String,
        action: Box<dyn gpui::Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.thread_menu = None;
        self.select_thread(Some(thread_id), window, cx);
        window.dispatch_action(action, cx);
        cx.notify();
    }

    /// The right-click menu of a sidebar thread: the commands that act on one thread.
    pub(super) fn render_thread_menu(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (thread_id, position) = self.thread_menu.clone()?;
        let thread = self.threads.get(&thread_id)?;
        let settle = if thread.is_settled() {
            "Move back from Settled"
        } else {
            "Settle"
        };
        let entries: [(&str, Box<dyn gpui::Action>); 4] = [
            ("Rename", Box::new(RenameThread)),
            ("Move to section…", Box::new(MoveToSection)),
            (settle, Box::new(ToggleSettled)),
            ("Archive", Box::new(ArchiveThread)),
        ];
        let mut menu = div()
            .id("thread-menu")
            .absolute()
            .left(position.x)
            .top(position.y)
            .w(px(220.))
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow_lg()
            .flex()
            .flex_col()
            .text_sm()
            .on_click(|_, _, cx| cx.stop_propagation());
        for (i, (label, action)) in entries.into_iter().enumerate() {
            let keys = keys_for(window, action.as_ref());
            let id = thread_id.clone();
            menu = menu.child(
                div()
                    .id(("thread-menu-item", i))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .flex()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.row_hover))
                    .child(label.to_string())
                    .child(div().text_xs().text_color(p.muted).child(keys))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.thread_menu_run(id.clone(), action.boxed_clone(), window, cx)
                    })),
            );
        }
        Some(
            div()
                .id("thread-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.thread_menu = None;
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.thread_menu = None;
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }
}

/// A thread's state in the sidebar: nothing when idle, a ring while it runs, a red dot when
/// it waits for the user, and an accent dot when a run finished unseen.
pub(super) fn status_icon(state: ThreadState, p: Palette) -> gpui::Div {
    let icon = div().flex_none().size(px(8.)).rounded_full();
    match state {
        ThreadState::Idle => icon,
        ThreadState::Running => icon.border_2().border_color(p.working),
        ThreadState::NeedsYou => icon.bg(p.danger),
        ThreadState::Unread => icon.bg(p.accent),
    }
}
