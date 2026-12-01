use super::*;

impl Workspace {
    pub(super) fn terminal_for(&self, key: &str, cx: &App) -> Option<Entity<TerminalPanel>> {
        self.terminal
            .clone()
            .filter(|panel| panel.read(cx).key == key)
    }

    /// Keeps the terminal on the open thread: a shown terminal follows the selection, and a
    /// hidden one for another thread is let go (its shell keeps running on the server).
    pub(super) fn sync_terminal(&mut self, cx: &mut Context<Self>) {
        let current = self
            .terminal
            .as_ref()
            .map(|panel| panel.read(cx).thread_id.clone());
        if current.is_some() && current == self.selected_thread {
            return;
        }
        if let Some(panel) = self.terminal.take() {
            panel.read(cx).detach();
        }
        if !self.terminal_visible {
            return;
        }
        let (Some(rpc), Some(thread_id)) = (self.rpc.clone(), self.selected_thread.clone()) else {
            self.terminal_visible = false;
            return;
        };
        let Some(cwd) = self.thread_folder(&thread_id) else {
            self.terminal_visible = false;
            self.notice = Some("Terminal: the thread's folder is unknown".into());
            return;
        };
        self.terminal = Some(cx.new(|cx| TerminalPanel::new(rpc, thread_id, cwd, cx)));
    }

    /// Where the thread's agent runs: its worktree, or its project's folder.
    pub(super) fn thread_folder(&self, thread_id: &str) -> Option<String> {
        let thread = self.threads.get(thread_id)?;
        if let Some(path) = &thread.worktree_path {
            return Some(path.clone());
        }
        self.projects
            .iter()
            .find(|p| p.id == thread.project_id)
            .map(|p| p.workspace_root.clone())
            .filter(|root| !root.is_empty())
    }

    pub(super) fn toggle_terminal(
        &mut self,
        _: &ToggleTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_visible {
            let focused = self
                .terminal
                .as_ref()
                .is_some_and(|panel| panel.focus_handle(cx).is_focused(window));
            if !focused && let Some(panel) = &self.terminal {
                window.focus(&panel.focus_handle(cx));
                cx.notify();
                return;
            }
            self.terminal_visible = false;
            window.focus(&self.composer.focus_handle(cx));
        } else {
            if self.selected_thread.is_none() {
                self.notice = Some("Open a thread to use its terminal.".into());
                cx.notify();
                return;
            }
            self.terminal_visible = true;
            self.sync_terminal(cx);
            if let Some(panel) = &self.terminal {
                window.focus(&panel.focus_handle(cx));
            }
        }
        cx.notify();
    }

    pub(super) fn clear_terminal(
        &mut self,
        _: &ClearTerminal,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = &self.terminal {
            panel.update(cx, |panel, cx| panel.clear(cx));
        }
    }

    pub(super) fn render_terminal(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.terminal_visible {
            return None;
        }
        let panel = self.terminal.clone()?;
        let folder = self
            .selected_thread
            .as_deref()
            .and_then(|id| self.thread_folder(id))
            .unwrap_or_default();
        Some(
            div()
                .h(px(280.))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .h(px(32.))
                        .px_4()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Terminal"))
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(p.muted)
                                .truncate()
                                .child(folder),
                        )
                        .child(
                            button(
                                "terminal-clear",
                                format!("Clear  {}", window.keystroke_text_for(&ClearTerminal)),
                                p,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.clear_terminal(&ClearTerminal, window, cx)
                                },
                            )),
                        )
                        .child(
                            button(
                                "terminal-close",
                                format!("Hide  {}", window.keystroke_text_for(&ToggleTerminal)),
                                p,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.terminal_visible = false;
                                    window.focus(&this.composer.focus_handle(cx));
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(div().flex_1().min_h_0().child(panel))
                .into_any_element(),
        )
    }
}
