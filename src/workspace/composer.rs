use super::*;

/// A file picked for the next message, while and after it uploads.
pub(super) struct PendingAttachment {
    pub(super) key: u64,
    pub(super) path: std::path::PathBuf,
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) mime: &'static str,
    pub(super) size: u64,
    /// The server's id, once it issued an upload URL.
    pub(super) attachment_id: Option<String>,
    pub(super) state: UploadState,
}

#[derive(Clone, PartialEq)]
pub(super) enum UploadState {
    Uploading,
    Ready,
    Failed(String),
}

impl PendingAttachment {
    pub(super) fn message_value(&self) -> Option<serde_json::Value> {
        let id = self.attachment_id.as_ref()?;
        (self.state == UploadState::Ready).then(|| {
            serde_json::json!({
                "type": self.kind, "id": id, "name": self.name,
                "mimeType": self.mime, "sizeBytes": self.size,
            })
        })
    }
}

impl Workspace {
    /// The model and modes a new thread in the project starts with: the latest thread's
    /// (see rpc::launch_defaults_from), with the model the user picked, if any.
    pub(super) fn launch_defaults(&self, project_id: &str) -> protocol::LaunchDefaults {
        let project = self.projects.iter().find(|p| p.id == project_id);
        let recent = self
            .threads
            .values()
            .filter(|t| t.project_id == project_id && t.model_selection.is_some())
            .max_by(|a, b| a.sort_key().cmp(b.sort_key()))
            .or_else(|| {
                self.threads
                    .values()
                    .max_by(|a, b| a.sort_key().cmp(b.sort_key()))
            });
        let mut defaults = rpc::launch_defaults_from(recent, project);
        if let Some(model) = &self.new_thread_model {
            defaults.model_selection = model.clone();
        } else if let Some(model) =
            protocol::usable_model(&defaults.model_selection, &|i| self.provider_usable(i))
        {
            // The last model's provider is missing here: start on one that runs.
            defaults.model_selection = model;
        }
        defaults.new_worktree = self.new_thread_worktree;
        defaults
    }

    pub(super) fn toggle_worktree(
        &mut self,
        _: &ToggleWorktree,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_thread_worktree = !self.new_thread_worktree;
        self.notice = Some(if self.new_thread_worktree {
            "New threads start in a git worktree of their own.".into()
        } else {
            "New threads start in the project folder.".into()
        });
        cx.notify();
    }

    /// The model the next new thread starts on.
    pub(super) fn new_thread_model(&self) -> serde_json::Value {
        match self.current_project_id() {
            Some(project_id) => self.launch_defaults(&project_id).model_selection,
            None => self.new_thread_model.clone().unwrap_or_else(|| {
                let (instance, model) = protocol::DEFAULT_MODEL_SELECTION;
                let default = protocol::model_selection(instance, model);
                protocol::usable_model(&default, &|i| self.provider_usable(i)).unwrap_or(default)
            }),
        }
    }

    /// The provider instance of the open thread, which its later turns keep.
    pub(super) fn thread_instance(&self) -> Option<String> {
        let thread = self.current_thread()?;
        let selection = thread.model_selection.as_ref()?;
        Some(protocol::selection_instance(selection).to_string()).filter(|i| !i.is_empty())
    }

    /// The model the composer's next message runs on: for an open thread, the one picked
    /// for its next turn or the one it runs on; otherwise the new thread's.
    pub(super) fn composer_model(&self) -> Option<serde_json::Value> {
        match self.current_thread() {
            Some(thread) => self
                .thread_model
                .as_ref()
                .filter(|(id, _)| *id == thread.id)
                .map(|(_, model)| model.clone())
                .or_else(|| thread.model_selection.clone()),
            None => Some(self.new_thread_model()),
        }
    }

    pub(super) fn cycle_model(&mut self, _: &CycleModel, _: &mut Window, cx: &mut Context<Self>) {
        match self.thread_instance() {
            Some(instance) => {
                let current = self.composer_model().unwrap_or_default();
                let next = protocol::next_usable_model(&current, &|i| i == instance);
                self.choose_model(next, cx);
            }
            None if self.current_thread().is_some() => {}
            None => {
                let next = protocol::next_usable_model(&self.new_thread_model(), &|i| {
                    self.provider_usable(i)
                });
                self.choose_model(next, cx);
            }
        }
    }

    /// Picks a model from the menu, `/model` or the shortcut: for an open thread it runs
    /// the next message, and only a model of the thread's provider can (a thread keeps its
    /// provider); otherwise the new thread starts on it.
    pub(super) fn choose_model(&mut self, next: serde_json::Value, cx: &mut Context<Self>) {
        let Some(thread) = self.current_thread() else {
            self.set_new_thread_model(next, cx);
            return;
        };
        let thread_id = thread.id.clone();
        let current = thread.model_selection.clone();
        let label = protocol::model_label(&next);
        if self.thread_instance().as_deref() != Some(protocol::selection_instance(&next)) {
            self.notice = Some(format!(
                "This thread runs on {}. Start a new thread to use {label}.",
                protocol::provider_label(&self.thread_instance().unwrap_or_default()),
            ));
        } else if current.as_ref().is_some_and(|c| same_model(c, &next)) {
            self.thread_model = None;
            self.notice = Some(format!("This thread stays on {label}."));
        } else {
            self.thread_model = Some((thread_id, next));
            self.notice = Some(format!("The next message runs on {label}."));
        }
        cx.notify();
    }

    pub(super) fn set_new_thread_model(&mut self, next: serde_json::Value, cx: &mut Context<Self>) {
        self.notice = Some(format!(
            "This thread starts on {}.",
            protocol::model_label(&next)
        ));
        self.new_thread_model = Some(next);
        cx.notify();
    }

    pub(super) fn send_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(rpc) = self.rpc.clone() else { return };
        if self
            .attachments
            .iter()
            .any(|a| a.state == UploadState::Uploading)
        {
            self.notice = Some("Wait for the attachments to finish uploading.".into());
            cx.notify();
            return;
        }
        let attachments: Vec<_> = self
            .attachments
            .iter()
            .filter_map(PendingAttachment::message_value)
            .collect();
        let pending_model = self.thread_model.take();
        if let Some(thread) = self.current_thread() {
            // Writing to a settled thread brings it back from Settled.
            if thread.is_settled() {
                rpc.dispatch("Unsettle", protocol::unsettle_thread(&thread.id));
            }
            let model = pending_model
                .filter(|(id, _)| *id == thread.id)
                .map(|(_, model)| model);
            rpc.dispatch(
                "Send",
                protocol::send_message(
                    &thread.id,
                    &text,
                    &attachments,
                    thread.is_working(),
                    model.as_ref(),
                ),
            );
        } else if let Some(project_id) = self.current_project_id() {
            if !self.any_provider_usable() {
                self.notice = Some(
                    "No agent CLI found on this computer. Install Codex CLI or Claude Code, sign in, then press Check again."
                        .into(),
                );
                cx.notify();
                return;
            }
            let defaults = self.launch_defaults(&project_id);
            rpc.launch_thread(protocol::launch_thread(
                &project_id,
                &defaults,
                &text,
                &attachments,
            ));
        } else {
            self.notice = Some("Add a project first: choose its folder with Add project.".into());
            cx.notify();
            return;
        }
        if let Some(thread) = self
            .selected_thread
            .clone()
            .and_then(|id| self.threads.get_mut(&id))
        {
            thread.settled_at = None;
        }
        self.composer.update(cx, |input, cx| input.set_text("", cx));
        self.attachments.clear();
        self.notice = None;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    /// Asks for a folder and adds it as a project, then starts a draft thread in it.
    pub(super) fn attach_files(
        &mut self,
        _: &AttachFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rpc.is_none() {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            this.update_in(cx, |this, _, cx| {
                for path in paths {
                    this.add_attachment(path);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks the server for an upload URL for one file; the upload follows the answer.
    pub(super) fn add_attachment(&mut self, path: std::path::PathBuf) {
        let Some(rpc) = self.rpc.clone() else { return };
        let (kind, mime) = protocol::attachment_kind(&path);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment".into());
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.next_query += 1;
        let key = self.next_query;
        let state = if size == 0 {
            UploadState::Failed("the file is empty".into())
        } else if size > protocol::attachment_limit(kind) {
            UploadState::Failed(format!(
                "larger than {} MB",
                protocol::attachment_limit(kind) >> 20
            ))
        } else {
            rpc.query(
                format!("upload:{key}"),
                protocol::method::CREATE_UPLOAD_URL,
                serde_json::json!({ "type": kind, "name": name, "mimeType": mime, "sizeBytes": size }),
            );
            UploadState::Uploading
        };
        self.attachments.push(PendingAttachment {
            key,
            path,
            kind,
            name,
            mime,
            size,
            attachment_id: None,
            state,
        });
    }

    pub(super) fn on_upload_url(
        &mut self,
        local: &str,
        result: Result<serde_json::Value, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(attachment) = self
            .attachments
            .iter_mut()
            .find(|a| a.key.to_string() == local)
        else {
            return;
        };
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                attachment.state = UploadState::Failed(error);
                return;
            }
        };
        let id = value.get("attachmentId").and_then(|v| v.as_str());
        let url = value.get("relativeUrl").and_then(|v| v.as_str());
        let (Some(id), Some(url), Some(origin)) = (id, url, self.server_url.clone()) else {
            attachment.state = UploadState::Failed("the server gave no upload URL".into());
            return;
        };
        attachment.attachment_id = Some(id.to_string());
        let key = attachment.key;
        let path = attachment.path.clone();
        let mime = attachment.mime;
        let url = format!("{origin}{url}");
        let task = cx.background_executor().spawn(async move {
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            ureq::post(&url)
                .header("Content-Type", mime)
                .send(&bytes[..])
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Some(a) = this.attachments.iter_mut().find(|a| a.key == key) {
                    a.state = match result {
                        Ok(()) => UploadState::Ready,
                        Err(error) => UploadState::Failed(error),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn remove_attachment(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.attachments.iter().position(|a| a.key == key) {
            let removed = self.attachments.remove(index);
            if let (Some(id), Some(rpc)) = (removed.attachment_id, &self.rpc) {
                rpc.query(
                    "delete-attachment",
                    protocol::method::DELETE_ATTACHMENT,
                    serde_json::json!({ "attachmentId": id }),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.composer.focus_handle(cx));
    }

    /// The models a new thread can start on, by provider; a missing provider's models are
    /// shown but cannot be picked.
    pub(super) fn render_model_menu(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let current = self.composer_model().unwrap_or_default();
        // An open thread keeps its provider: the others' models start a new thread instead.
        let keep = self.thread_instance();
        let mut menu = div().flex().flex_col().gap_1().text_sm();
        let mut last_instance = "";
        for (instance, model, label) in protocol::MODEL_CHOICES {
            let other_provider = keep.as_deref().is_some_and(|k| k != *instance);
            let usable = self.provider_usable(instance) && !other_provider;
            if *instance != last_instance {
                last_instance = instance;
                let status = self
                    .providers
                    .as_ref()
                    .and_then(|list| list.iter().find(|pr| pr.instance_id == *instance));
                let note = match status {
                    _ if other_provider => "new threads only".to_string(),
                    Some(pr) if pr.installed => pr.version.clone().unwrap_or_default(),
                    Some(pr) => format!("`{}` not found", pr.command),
                    None => String::new(),
                };
                menu = menu.child(
                    div()
                        .mt_1()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .text_color(p.muted)
                        .child(protocol::provider_label(instance))
                        .child(note),
                );
            }
            let selected = protocol::selection_instance(&current) == *instance
                && current.get("model").and_then(|m| m.as_str()) == Some(*model);
            let selection = protocol::model_selection(instance, model);
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("model-{instance}-{model}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .when(selected, |el| el.bg(p.row_selected))
                    .when(usable, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(p.row_hover))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.composer_menu = None;
                                this.choose_model(selection.clone(), cx);
                            }))
                    })
                    .when(!usable, |el| el.text_color(p.muted))
                    .child(format!("{}{label}", if selected { "✓ " } else { "" })),
            );
        }
        menu.into_any_element()
    }

    pub(super) fn toggle_composer_menu(&mut self, menu: ComposerMenu, cx: &mut Context<Self>) {
        self.composer_menu = (self.composer_menu != Some(menu)).then_some(menu);
        cx.notify();
    }

    /// The projects a new thread can start in.
    fn render_project_menu(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current_project_id();
        let mut menu = div().flex().flex_col().gap_0p5().text_sm().child(
            div()
                .px_2()
                .text_xs()
                .text_color(p.muted)
                .child("Start the thread in"),
        );
        for project in self.projects.iter().filter(|p| p.archived_at.is_none()) {
            let selected = current.as_deref() == Some(project.id.as_str());
            let id = project.id.clone();
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("project-pick-{id}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.row_hover))
                    .when(selected, |el| el.bg(p.row_selected))
                    .child(format!(
                        "{}{}",
                        if selected { "✓ " } else { "" },
                        project.title
                    ))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.composer_menu = None;
                        this.new_thread_in(id.clone(), window, cx);
                    })),
            );
        }
        menu.into_any_element()
    }

    /// Where a new thread runs: the project folder or a new git worktree.
    fn render_folder_menu(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut menu = div().flex().flex_col().gap_0p5().text_sm().child(
            div()
                .px_2()
                .text_xs()
                .text_color(p.muted)
                .child("Run the thread in"),
        );
        for (worktree, label, detail) in [
            (
                false,
                "Project folder",
                "Work directly in the project's checkout",
            ),
            (
                true,
                "New worktree",
                "A new branch and git worktree from HEAD",
            ),
        ] {
            let selected = self.new_thread_worktree == worktree;
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("folder-pick-{worktree}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .flex()
                    .gap_3()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.row_hover))
                    .when(selected, |el| el.bg(p.row_selected))
                    .child(
                        div()
                            .w(px(140.))
                            .child(format!("{}{label}", if selected { "✓ " } else { "" })),
                    )
                    .child(div().text_color(p.muted).child(detail))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.composer_menu = None;
                        if this.new_thread_worktree != worktree {
                            this.toggle_worktree(&ToggleWorktree, window, cx);
                        }
                    })),
            );
        }
        menu.into_any_element()
    }

    pub(super) fn render_composer(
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
            .unwrap_or_else(|| "No project".into());
        let with_keys = |label: String, keys: String| {
            if keys.is_empty() {
                label
            } else {
                format!("{label}  {keys}")
            }
        };
        let open = self.composer_menu;
        let chip = |id: &'static str, label: String, menu: Option<ComposerMenu>| {
            let is_open = menu.is_some() && open == menu;
            let el = dynamic_button(
                id.into(),
                match menu {
                    Some(_) => format!("{label} {}", if is_open { "▴" } else { "▾" }),
                    None => label,
                },
                p,
            )
            .text_xs()
            .when(is_open, |el| el.bg(p.row_selected));
            match menu {
                Some(menu) => el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_composer_menu(menu, cx)
                })),
                None => el.cursor_default(),
            }
        };
        // A new thread's choices open menus; an open thread shows what it runs on.
        let mut tools = div().flex().flex_wrap().items_center().gap_1p5();
        match thread {
            Some(thread) => {
                let pending = self
                    .thread_model
                    .as_ref()
                    .is_some_and(|(id, _)| *id == thread.id);
                let model = match self.composer_model() {
                    Some(model) if pending => {
                        format!("{} · next message", protocol::model_label(&model))
                    }
                    Some(model) => protocol::model_label(&model),
                    None => "Default model".into(),
                };
                let model_menu = self.thread_instance().map(|_| ComposerMenu::Model);
                let place = match (&thread.worktree_path, &thread.branch) {
                    (Some(_), Some(branch)) => format!("Worktree {branch}"),
                    (Some(_), None) => "Worktree".to_string(),
                    _ => "Project folder".to_string(),
                };
                tools = tools
                    .child(chip("chip-model", model, model_menu))
                    .child(chip("chip-folder", place, None));
            }
            None => {
                tools = tools
                    .child(chip(
                        "chip-project",
                        project_title,
                        Some(ComposerMenu::Project),
                    ))
                    .child(chip(
                        "chip-model",
                        protocol::model_label(&self.new_thread_model()),
                        Some(ComposerMenu::Model),
                    ))
                    .child(chip(
                        "chip-folder",
                        if self.new_thread_worktree {
                            "New worktree".into()
                        } else {
                            "Project folder".into()
                        },
                        Some(ComposerMenu::Folder),
                    ));
            }
        }
        tools = tools.child(
            dynamic_button(
                "attach-files".into(),
                with_keys("Attach".into(), window.keystroke_text_for(&AttachFiles)),
                p,
            )
            .text_xs()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.attach_files(&AttachFiles, window, cx)
            })),
        );
        let has_text = !self.composer.read(cx).text().trim().is_empty();
        let slash = self.slash_items(cx);
        let send_label = match (&slash, thread) {
            (Some(_), _) => "Run",
            (None, Some(t)) if t.is_working() => "Queue",
            _ => "Send",
        };
        tools = tools.child(div().flex_1()).child(
            div()
                .id("composer-send")
                .px_3()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .map(|el| {
                    if has_text {
                        el.bg(p.text).text_color(p.background).cursor_pointer()
                    } else {
                        el.border_1().border_color(p.border).text_color(p.muted)
                    }
                })
                .child(format!("{send_label} ⏎"))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    if !this.slash_submit(window, cx) {
                        this.send_composer(window, cx);
                    }
                })),
        );
        let chips = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(self.attachments.iter().map(|a| {
                let key = a.key;
                let (label, color) = match &a.state {
                    UploadState::Uploading => (format!("{} · uploading…", a.name), p.muted),
                    UploadState::Ready => (a.name.clone(), p.text),
                    UploadState::Failed(error) => {
                        (format!("{} · failed: {error}", a.name), p.danger)
                    }
                };
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(color)
                    .child(label)
                    .child(
                        div()
                            .id(SharedString::from(format!("attachment-remove-{key}")))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(p.muted)
                            .hover(|el| el.bg(p.row_hover))
                            .child("✕")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.remove_attachment(key, cx)
                            })),
                    )
            }));
        let menu: Option<AnyElement> = match (&slash, open, thread) {
            (Some(items), _, _) => Some(self.render_slash_menu(items, p, window)),
            (None, Some(ComposerMenu::Project), None) => Some(self.render_project_menu(p, cx)),
            (None, Some(ComposerMenu::Model), _) => Some(self.render_model_menu(p, cx)),
            (None, Some(ComposerMenu::Folder), None) => Some(self.render_folder_menu(p, cx)),
            _ => None,
        };
        let hint = format!(
            "Enter sends · Shift-Enter new line · / for commands · {} shortcuts",
            window.keystroke_text_for(&ToggleShortcuts),
        );
        div()
            .px_8()
            .pb_5()
            .pt_2()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .rounded_2xl()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .shadow_sm()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(menu, |el, menu| {
                        el.child(div().pb_2().border_b_1().border_color(p.border).child(menu))
                    })
                    .when(!self.attachments.is_empty(), |el| el.child(chips))
                    .child(self.composer.clone())
                    .child(tools),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .text_xs()
                    .text_color(p.muted)
                    .child(hint)
                    .when_some(self.notice.clone(), |el, notice| el.child(notice)),
            )
            .into_any_element()
    }
}

/// The menus the composer's toolbar opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ComposerMenu {
    Project,
    Model,
    Folder,
}

/// Whether two selections name the same model of the same provider instance.
fn same_model(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    protocol::selection_instance(a) == protocol::selection_instance(b)
        && a.get("model") == b.get("model")
}
