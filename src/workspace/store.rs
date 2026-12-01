use super::*;

impl Workspace {
    pub(super) fn on_rpc_event(
        &mut self,
        event: RpcEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RpcEvent::Connecting => {
                if self.status != Status::Connected {
                    self.status = Status::Connecting;
                }
            }
            RpcEvent::Connected => {
                self.status = Status::Connected;
                self.refresh_providers();
            }
            RpcEvent::Disconnected(reason) => {
                self.status = Status::Disconnected(reason);
                self.shell_synced = false;
            }
            RpcEvent::Unauthorized(reason) => {
                self.rpc = None;
                self.status = Status::NeedsPairing(Some(format!(
                    "The server did not accept the saved token ({reason}). Pair again."
                )));
                window.focus(&self.pair_input.focus_handle(cx));
                // An expired token for a server on this machine can be replaced without asking.
                if self.server_is_local
                    && !self.repaired_once
                    && std::env::var_os("T3_TOKEN").is_none()
                {
                    self.repaired_once = true;
                    self.pair_local(window, cx);
                }
            }
            RpcEvent::Shell(item) => {
                self.on_shell_item(item);
                self.sync_ticker(cx);
            }
            RpcEvent::Thread { thread_id, item } => {
                if self.selected_thread.as_deref() == Some(thread_id.as_str()) {
                    self.on_thread_item(item);
                    self.focus_request(window, cx);
                }
            }
            RpcEvent::CommandFailed { label, error } => {
                self.notice = Some(format!("{label} failed: {error}"));
            }
            RpcEvent::Terminal { key, value } => {
                if let Some(panel) = self.terminal_for(&key, cx) {
                    panel.update(cx, |panel, cx| panel.on_event(value, cx));
                }
            }
            RpcEvent::TerminalEnded { key, error } => {
                if let Some(panel) = self.terminal_for(&key, cx) {
                    panel.update(cx, |panel, cx| panel.on_ended(error, cx));
                }
            }
            RpcEvent::QueryResult { key, result } => {
                if key.starts_with("terminal") {
                    if let Some(panel) = self.terminal_for(&key, cx) {
                        panel.update(cx, |panel, _| panel.on_write_done());
                    }
                    if let Err(error) = result {
                        self.notice = Some(format!("Terminal: {error}"));
                    }
                } else if let Some(local) = key.strip_prefix("upload:") {
                    self.on_upload_url(local, result, window, cx);
                } else {
                    self.on_query_result(key, result);
                }
            }
            RpcEvent::Launched { thread_id } => {
                if let Some(thread_id) = thread_id {
                    self.select_thread(Some(thread_id), window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn on_shell_item(&mut self, item: ShellStreamItem) {
        match item {
            ShellStreamItem::Snapshot { snapshot } => {
                self.projects = snapshot.projects;
                self.threads = snapshot
                    .threads
                    .into_iter()
                    .map(|thread| (thread.id.clone(), thread))
                    .collect();
                self.sort_projects();
                // A snapshot is the whole shell. The completion marker only comes when the
                // subscription asks for it, which this client does not.
                self.shell_synced = true;
            }
            ShellStreamItem::Synchronized => self.shell_synced = true,
            ShellStreamItem::ProjectUpdated { project } => {
                match self.projects.iter_mut().find(|p| p.id == project.id) {
                    Some(existing) => *existing = project,
                    None => self.projects.push(project),
                }
                self.sort_projects();
            }
            ShellStreamItem::ProjectRemoved { project_id } => {
                self.projects.retain(|p| p.id != project_id);
            }
            ShellStreamItem::ThreadUpdated { location, thread } => {
                if location == "active" {
                    self.threads.insert(thread.id.clone(), thread);
                } else {
                    self.threads.remove(&thread.id);
                }
                self.mark_seen();
            }
            ShellStreamItem::ThreadRemoved { thread_id } => {
                self.threads.remove(&thread_id);
            }
            ShellStreamItem::Unknown => {}
        }
    }

    /// The open thread's latest run counts as seen: its sidebar icon does not say unread.
    pub(super) fn mark_seen(&mut self) {
        if let Some(thread) = self.current_thread()
            && let Some(run) = thread.latest_run_id.clone()
        {
            let id = thread.id.clone();
            self.seen_runs.insert(id, run);
        }
    }

    pub(super) fn sort_projects(&mut self) {
        self.projects.sort_by(|a, b| {
            b.pinned_at
                .is_some()
                .cmp(&a.pinned_at.is_some())
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
    }

    pub(super) fn on_thread_item(&mut self, item: ThreadStreamItem) {
        match item {
            ThreadStreamItem::Snapshot { projection } => {
                self.turns = TurnLedger::from_projection(&projection);
                self.refresh_diff();
                self.refresh_pull_requests();
                self.refresh_change_stats();
                self.requests = projection
                    .turn_items
                    .iter()
                    .filter_map(protocol::request_from_item)
                    .collect();
                self.activities = projection
                    .turn_items
                    .iter()
                    .filter_map(crate::activity::activity_from_item)
                    .collect();
                self.activities
                    .sort_by(|a, b| a.started_at.cmp(&b.started_at));
                self.messages = projection.messages;
                self.messages.extend(
                    projection
                        .turn_items
                        .iter()
                        .filter_map(protocol::error_message_from_item),
                );
                self.messages
                    .sort_by(|a, b| a.created_at.cmp(&b.created_at));
                self.messages_loaded = true;
                self.scroll_to_end();
            }
            ThreadStreamItem::Event { event } => {
                if self.turns.apply_event(&event) {
                    self.refresh_diff();
                    self.refresh_pull_requests();
                    self.refresh_change_stats();
                }
                if let Some(request) = protocol::request_from_event(&event) {
                    match self.requests.iter_mut().find(|r| r.id == request.id) {
                        Some(existing) => *existing = request,
                        None => self.requests.push(request),
                    }
                    self.scroll_to_end();
                }
                if let Some(activity) = crate::activity::activity_from_event(&event) {
                    match self.activities.iter_mut().find(|a| a.id == activity.id) {
                        Some(existing) => *existing = activity,
                        None => {
                            let at = self
                                .activities
                                .partition_point(|a| a.started_at <= activity.started_at);
                            self.activities.insert(at, activity);
                        }
                    }
                    self.scroll_to_end();
                }
                if let Some(message) = protocol::message_from_event(&event)
                    .or_else(|| protocol::error_message_from_event(&event))
                {
                    match self.messages.iter_mut().find(|m| m.id == message.id) {
                        Some(existing) => *existing = message,
                        None => {
                            let at = self
                                .messages
                                .partition_point(|m| m.created_at <= message.created_at);
                            self.messages.insert(at, message);
                        }
                    }
                    self.scroll_to_end();
                }
            }
            ThreadStreamItem::Synchronized => self.messages_loaded = true,
            ThreadStreamItem::Unknown => {}
        }
    }

    pub(super) fn on_query_result(
        &mut self,
        key: String,
        result: Result<serde_json::Value, String>,
    ) {
        if key.starts_with("prs:") {
            return self.on_pull_requests(&key, result);
        }
        if key == "providers" {
            return self.on_providers(result);
        }
        if key.starts_with("stats:") {
            return self.on_change_stats(&key, result);
        }
        let Some(diff) = &mut self.diff else { return };
        if diff.request_key.as_deref() != Some(key.as_str()) {
            return;
        }
        diff.request_key = None;
        diff.state = match result {
            Ok(value) => {
                let files = crate::diff_files::split_files(&protocol::turn_diff_lines(&value));
                if files.is_empty() {
                    DiffState::Empty
                } else {
                    diff.file = diff.file.min(files.len() - 1);
                    DiffState::Ready(Rc::new(files))
                }
            }
            Err(error) => {
                // Ask again next time something changes.
                diff.range = None;
                DiffState::Failed(error)
            }
        };
    }
}
