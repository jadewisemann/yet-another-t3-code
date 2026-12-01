//! The main window: sidebar of projects and threads, the open conversation, and the composer.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla,
    PathPromptOptions, ScrollHandle, SharedString, Subscription, Task, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};

use crate::config::{self, Connection};
use crate::keymap::*;
use crate::local;
use crate::protocol::{
    self, ConversationMessage, DiffLineKind, ProjectShell, PullRequest, RequestItem, SectionKey,
    ShellStreamItem, ThreadShell, ThreadStreamItem, TurnLedger,
};
use crate::rpc::{self, RpcEvent, RpcHandle};
use crate::terminal::TerminalPanel;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, Palette, Theme};

#[derive(Clone, Debug, PartialEq)]
enum Status {
    NeedsPairing(Option<String>),
    Pairing,
    /// Looking for T3 Code on this machine and pairing with it.
    PairingLocal,
    Connecting,
    Connected,
    Disconnected(String),
}

/// The diff panel: which turns it shows and what the server answered.
struct DiffView {
    last_turn_only: bool,
    /// The thread and turn range the current answer is for, as (thread, from, to).
    range: Option<(String, u64, u64)>,
    /// The query in flight; answers to older queries are dropped.
    request_key: Option<String>,
    state: DiffState,
    scroll: UniformListScrollHandle,
}

/// A sidebar section and its threads, in display order.
type Section<'a> = (SectionKey, Vec<&'a ThreadShell>);

/// The pull requests of the open thread's branches, as the server last listed them.
#[derive(Default)]
struct PullRequests {
    /// The thread and latest turn the list is for, so it is asked again after each turn.
    for_turn: Option<(String, u64)>,
    request_key: Option<String>,
    list: Vec<PullRequest>,
    error: Option<String>,
}

/// Which sidebar sections are folded, saved in `sidebar.json`. Settled sections start folded.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidebarState {
    /// `<project id>\n<section id>` of folded named and unsorted sections.
    #[serde(default)]
    collapsed: HashSet<String>,
    /// Projects whose settled section is unfolded.
    #[serde(default)]
    settled_open: HashSet<String>,
}

impl SidebarState {
    fn load() -> Self {
        std::fs::read_to_string(config::config_file("sidebar.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::create_dir_all(config::config_dir());
            let _ = std::fs::write(config::config_file("sidebar.json"), text);
        }
    }

    fn is_folded(&self, project_id: &str, key: &SectionKey) -> bool {
        match key {
            SectionKey::Settled => !self.settled_open.contains(project_id),
            _ => self
                .collapsed
                .contains(&format!("{project_id}\n{}", key.id())),
        }
    }

    fn toggle(&mut self, project_id: &str, key: &SectionKey) {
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

enum DiffState {
    Empty,
    Loading,
    Ready(Rc<Vec<(DiffLineKind, SharedString)>>),
    Failed(String),
}

/// A file picked for the next message, while and after it uploads.
struct PendingAttachment {
    key: u64,
    path: std::path::PathBuf,
    kind: &'static str,
    name: String,
    mime: &'static str,
    size: u64,
    /// The server's id, once it issued an upload URL.
    attachment_id: Option<String>,
    state: UploadState,
}

#[derive(Clone, PartialEq)]
enum UploadState {
    Uploading,
    Ready,
    Failed(String),
}

impl PendingAttachment {
    fn message_value(&self) -> Option<serde_json::Value> {
        let id = self.attachment_id.as_ref()?;
        (self.state == UploadState::Ready).then(|| {
            serde_json::json!({
                "type": self.kind, "id": id, "name": self.name,
                "mimeType": self.mime, "sizeBytes": self.size,
            })
        })
    }
}

pub struct Workspace {
    focus_handle: FocusHandle,
    status: Status,
    rpc: Option<RpcHandle>,
    projects: Vec<ProjectShell>,
    threads: HashMap<String, ThreadShell>,
    shell_synced: bool,
    selected_thread: Option<String>,
    /// Set while composing the first message of a new thread in this project.
    draft_project: Option<String>,
    /// The model new threads start on, once picked; otherwise the latest thread's.
    new_thread_model: Option<serde_json::Value>,
    /// New threads start in a git worktree of their own.
    new_thread_worktree: bool,
    messages: Vec<ConversationMessage>,
    messages_loaded: bool,
    /// Approvals and questions in the open thread, by turn item id.
    requests: Vec<RequestItem>,
    /// Runs and checkpoints of the open thread, to know its latest turn.
    turns: TurnLedger,
    /// Set while the diff panel is open.
    diff: Option<DiffView>,
    terminal: Option<Entity<TerminalPanel>>,
    terminal_visible: bool,
    /// Files picked for the next message.
    attachments: Vec<PendingAttachment>,
    /// The server's origin, for uploads.
    server_url: Option<String>,
    next_query: u64,
    /// Options picked so far for questions, by request id then question id.
    picked_answers: HashMap<String, BTreeMap<String, String>>,
    composer: Entity<TextInput>,
    rename_input: Entity<TextInput>,
    renaming: bool,
    /// Set while choosing the open thread's section in the header.
    section_input: Entity<TextInput>,
    choosing_section: bool,
    sidebar_state: SidebarState,
    pull_requests: PullRequests,
    /// The agent CLIs on the server's machine; `None` until the server says, or when it
    /// cannot (T3 Code itself).
    providers: Option<Vec<protocol::ProviderStatus>>,
    providers_loading: bool,
    model_menu_open: bool,
    pair_input: Entity<TextInput>,
    /// The current server is on this machine, so a rejected token can be replaced silently.
    server_is_local: bool,
    /// Pairing again after a rejected token happens once per launch, so a server that keeps
    /// refusing (an incompatible protocol, say) does not loop.
    repaired_once: bool,
    sidebar_visible: bool,
    shortcuts_visible: bool,
    notice: Option<String>,
    scroll: ScrollHandle,
    _rpc_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(config_notice: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| TextInput::new("Message the agent…", cx));
        let rename_input = cx.new(|cx| TextInput::new("Thread name", cx));
        let section_input =
            cx.new(|cx| TextInput::new("Section name (empty: no section, Tab: complete)", cx));
        let pair_input = cx.new(|cx| TextInput::new("http://127.0.0.1:3773/pair#token=…", cx));

        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::Submit = event {
                        this.send_composer(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &rename_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submit => this.commit_rename(window, cx),
                    InputEvent::Cancel => this.cancel_rename(window, cx),
                    InputEvent::Complete | InputEvent::Changed => {}
                },
            ),
            cx.subscribe_in(
                &section_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submit => this.commit_section(window, cx),
                    InputEvent::Cancel => this.cancel_section(window, cx),
                    InputEvent::Complete => this.complete_section(cx),
                    InputEvent::Changed => cx.notify(),
                },
            ),
            cx.subscribe_in(
                &pair_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::Submit = event {
                        this.pair(window, cx);
                    }
                },
            ),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            status: Status::NeedsPairing(None),
            rpc: None,
            projects: Vec::new(),
            threads: HashMap::new(),
            shell_synced: false,
            selected_thread: None,
            draft_project: None,
            new_thread_model: None,
            new_thread_worktree: false,
            messages: Vec::new(),
            messages_loaded: false,
            requests: Vec::new(),
            turns: TurnLedger::default(),
            diff: None,
            terminal: None,
            terminal_visible: false,
            attachments: Vec::new(),
            server_url: None,
            next_query: 0,
            picked_answers: HashMap::new(),
            composer,
            rename_input,
            renaming: false,
            section_input,
            choosing_section: false,
            sidebar_state: SidebarState::load(),
            pull_requests: PullRequests::default(),
            providers: None,
            providers_loading: false,
            model_menu_open: false,
            pair_input,
            server_is_local: false,
            repaired_once: false,
            sidebar_visible: true,
            shortcuts_visible: false,
            notice: config_notice,
            scroll: ScrollHandle::new(),
            _rpc_task: None,
            _subscriptions: subscriptions,
        };
        match config::load_connection() {
            Some(connection) => this.start_server_and_connect(connection, window, cx),
            None => {
                window.focus(&this.pair_input.focus_handle(cx));
                this.pair_local(window, cx);
            }
        }
        this
    }

    fn connect(&mut self, connection: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded();
        self.server_is_local = local::is_local(&connection);
        self.server_url = Some(connection.server_url.trim_end_matches('/').to_string());
        self.rpc = Some(rpc::start(connection, tx));
        self.status = Status::Connecting;
        self._rpc_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let alive = this
                    .update_in(cx, |this, window, cx| this.on_rpc_event(event, window, cx))
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    fn on_rpc_event(&mut self, event: RpcEvent, window: &mut Window, cx: &mut Context<Self>) {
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
            RpcEvent::Shell(item) => self.on_shell_item(item),
            RpcEvent::Thread { thread_id, item } => {
                if self.selected_thread.as_deref() == Some(thread_id.as_str()) {
                    self.on_thread_item(item);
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

    fn on_shell_item(&mut self, item: ShellStreamItem) {
        match item {
            ShellStreamItem::Snapshot { snapshot } => {
                self.projects = snapshot.projects;
                self.threads = snapshot
                    .threads
                    .into_iter()
                    .map(|thread| (thread.id.clone(), thread))
                    .collect();
                self.sort_projects();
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
            }
            ShellStreamItem::ThreadRemoved { thread_id } => {
                self.threads.remove(&thread_id);
            }
            ShellStreamItem::Unknown => {}
        }
    }

    fn sort_projects(&mut self) {
        self.projects.sort_by(|a, b| {
            b.pinned_at
                .is_some()
                .cmp(&a.pinned_at.is_some())
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
    }

    fn on_thread_item(&mut self, item: ThreadStreamItem) {
        match item {
            ThreadStreamItem::Snapshot { projection } => {
                self.turns = TurnLedger::from_projection(&projection);
                self.refresh_diff();
                self.refresh_pull_requests();
                self.requests = projection
                    .turn_items
                    .iter()
                    .filter_map(protocol::request_from_item)
                    .collect();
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
                }
                if let Some(request) = protocol::request_from_event(&event) {
                    match self.requests.iter_mut().find(|r| r.id == request.id) {
                        Some(existing) => *existing = request,
                        None => self.requests.push(request),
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

    /// Asks for the diff the panel should show, unless it already has it.
    fn refresh_diff(&mut self) {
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
    fn refresh_pull_requests(&mut self) {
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

    fn on_pull_requests(&mut self, key: &str, result: Result<serde_json::Value, String>) {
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

    fn open_pull_request(&mut self, _: &OpenPullRequest, _: &mut Window, cx: &mut Context<Self>) {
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

    /// Asks the server which agent CLIs it can run.
    fn refresh_providers(&mut self) {
        let Some(rpc) = &self.rpc else { return };
        self.providers_loading = true;
        rpc.query(
            "providers",
            protocol::method::GET_PROVIDERS,
            serde_json::json!({}),
        );
    }

    fn on_providers(&mut self, result: Result<serde_json::Value, String>) {
        self.providers_loading = false;
        // A server without the method (T3 Code itself) says nothing about its providers.
        self.providers = result.ok().map(|value| protocol::providers_from(&value));
        // A model picked for a provider that turned out to be missing gives way.
        if let Some(model) = &self.new_thread_model {
            if !self.provider_usable(protocol::selection_instance(model)) {
                self.new_thread_model = None;
            }
        }
    }

    /// Whether threads can run on a provider instance. Unknown means yes.
    fn provider_usable(&self, instance: &str) -> bool {
        match &self.providers {
            None => true,
            Some(list) => list
                .iter()
                .find(|p| p.instance_id == instance)
                .is_none_or(|p| p.installed),
        }
    }

    fn any_provider_usable(&self) -> bool {
        match &self.providers {
            None => true,
            Some(list) => list.is_empty() || list.iter().any(|p| p.installed),
        }
    }

    fn on_query_result(&mut self, key: String, result: Result<serde_json::Value, String>) {
        if key.starts_with("prs:") {
            return self.on_pull_requests(&key, result);
        }
        if key == "providers" {
            return self.on_providers(result);
        }
        let Some(diff) = &mut self.diff else { return };
        if diff.request_key.as_deref() != Some(key.as_str()) {
            return;
        }
        diff.request_key = None;
        diff.state = match result {
            Ok(value) => {
                let lines: Vec<_> = protocol::turn_diff_lines(&value)
                    .into_iter()
                    .map(|(kind, line)| (kind, SharedString::from(line)))
                    .collect();
                if lines.is_empty() {
                    DiffState::Empty
                } else {
                    DiffState::Ready(Rc::new(lines))
                }
            }
            Err(error) => {
                // Ask again next time something changes.
                diff.range = None;
                DiffState::Failed(error)
            }
        };
    }

    fn terminal_for(&self, key: &str, cx: &App) -> Option<Entity<TerminalPanel>> {
        self.terminal
            .clone()
            .filter(|panel| panel.read(cx).key == key)
    }

    /// Keeps the terminal on the open thread: a shown terminal follows the selection, and a
    /// hidden one for another thread is let go (its shell keeps running on the server).
    fn sync_terminal(&mut self, cx: &mut Context<Self>) {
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
    fn thread_folder(&self, thread_id: &str) -> Option<String> {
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

    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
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

    fn clear_terminal(&mut self, _: &ClearTerminal, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = &self.terminal {
            panel.update(cx, |panel, cx| panel.clear(cx));
        }
    }

    fn render_terminal(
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

    fn toggle_diff(&mut self, _: &ToggleDiff, _: &mut Window, cx: &mut Context<Self>) {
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

    fn toggle_diff_scope(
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

    fn scroll_to_end(&self) {
        let count = self.visible_messages().count();
        if count > 0 {
            self.scroll.scroll_to_item(count - 1);
        }
    }

    fn visible_messages(&self) -> impl Iterator<Item = &ConversationMessage> {
        self.messages
            .iter()
            .filter(|m| m.workflow_script != Some(true) && !(m.text.is_empty() && !m.streaming))
    }

    /// Projects with their sections of listed threads, newest activity first, in sidebar
    /// order.
    fn sidebar_groups(&self) -> Vec<(&ProjectShell, Vec<Section<'_>>)> {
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
    fn sidebar_order(&self) -> Vec<String> {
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
    fn current_section(&self) -> Option<(String, SectionKey)> {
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

    fn toggle_section(&mut self, _: &ToggleSection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((project_id, key)) = self.current_section() {
            self.sidebar_state.toggle(&project_id, &key);
            cx.notify();
        }
    }

    fn toggle_settled_section(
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
    fn neighbor_of(&self, thread_id: &str) -> Option<String> {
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
    fn toggle_settled(&mut self, _: &ToggleSettled, window: &mut Window, cx: &mut Context<Self>) {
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

    fn move_to_section(&mut self, _: &MoveToSection, window: &mut Window, cx: &mut Context<Self>) {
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
    fn section_suggestions(&self, cx: &App) -> Vec<String> {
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

    fn complete_section(&mut self, cx: &mut Context<Self>) {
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

    fn commit_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn cancel_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing_section = false;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    /// The model and modes a new thread in the project starts with: the latest thread's
    /// (see rpc::launch_defaults_from), with the model the user picked, if any.
    fn launch_defaults(&self, project_id: &str) -> protocol::LaunchDefaults {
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

    fn toggle_worktree(&mut self, _: &ToggleWorktree, _: &mut Window, cx: &mut Context<Self>) {
        self.new_thread_worktree = !self.new_thread_worktree;
        self.notice = Some(if self.new_thread_worktree {
            "New threads start in a git worktree of their own.".into()
        } else {
            "New threads start in the project folder.".into()
        });
        cx.notify();
    }

    /// The model the next new thread starts on.
    fn new_thread_model(&self) -> serde_json::Value {
        match self.current_project_id() {
            Some(project_id) => self.launch_defaults(&project_id).model_selection,
            None => self.new_thread_model.clone().unwrap_or_else(|| {
                let (instance, model) = protocol::DEFAULT_MODEL_SELECTION;
                let default = protocol::model_selection(instance, model);
                protocol::usable_model(&default, &|i| self.provider_usable(i)).unwrap_or(default)
            }),
        }
    }

    fn cycle_model(&mut self, _: &CycleModel, _: &mut Window, cx: &mut Context<Self>) {
        let next =
            protocol::next_usable_model(&self.new_thread_model(), &|i| self.provider_usable(i));
        self.set_new_thread_model(next, cx);
    }

    fn set_new_thread_model(&mut self, next: serde_json::Value, cx: &mut Context<Self>) {
        self.notice = Some(if self.current_thread().is_some() {
            format!(
                "New threads start on {}. This thread keeps its model.",
                protocol::model_label(&next)
            )
        } else {
            format!("This thread starts on {}.", protocol::model_label(&next))
        });
        self.new_thread_model = Some(next);
        cx.notify();
    }

    fn current_thread(&self) -> Option<&ThreadShell> {
        self.selected_thread
            .as_ref()
            .and_then(|id| self.threads.get(id))
    }

    fn current_project_id(&self) -> Option<String> {
        self.draft_project
            .clone()
            .or_else(|| self.current_thread().map(|t| t.project_id.clone()))
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|p| p.archived_at.is_none())
                    .map(|p| p.id.clone())
            })
    }

    fn select_thread(
        &mut self,
        thread_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming {
            self.renaming = false;
        }
        self.choosing_section = false;
        if thread_id.is_some() {
            self.draft_project = None;
        }
        if self.selected_thread != thread_id {
            self.selected_thread = thread_id.clone();
            self.messages.clear();
            self.messages_loaded = false;
            self.turns = TurnLedger::default();
            self.refresh_diff();
            self.refresh_pull_requests();
            if let Some(rpc) = &self.rpc {
                rpc.subscribe_thread(thread_id.clone());
            }
            self.sync_terminal(cx);
        }
        if let Some(thread_id) = &thread_id
            && let Some(rpc) = &self.rpc
        {
            rpc.dispatch("Mark visited", protocol::visit_thread(thread_id));
        }
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    fn send_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some(thread) = self.current_thread() {
            // Writing to a settled thread brings it back from Settled.
            if thread.is_settled() {
                rpc.dispatch("Unsettle", protocol::unsettle_thread(&thread.id));
            }
            rpc.dispatch(
                "Send",
                protocol::send_message(&thread.id, &text, &attachments, thread.is_working()),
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

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.pair_input.read(cx).text().trim().to_string();
        if link.is_empty() {
            return;
        }
        self.status = Status::Pairing;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { config::pair(&link) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(connection) => {
                    this.pair_input
                        .update(cx, |input, cx| input.set_text("", cx));
                    this.connect(connection, window, cx);
                }
                Err(error) => {
                    this.status = Status::NeedsPairing(Some(format!("{error:#}")));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // Actions

    fn new_thread(&mut self, _: &NewThread, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.current_project_id();
        self.select_thread(None, window, cx);
        self.draft_project = project;
        cx.notify();
    }

    fn waiting_requests(&self) -> impl Iterator<Item = &RequestItem> {
        self.requests.iter().filter(|r| r.is_waiting())
    }

    fn respond_approval(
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
        cx.notify();
    }

    /// Records an option for one question, and sends the answers once every question has one.
    fn pick_answer(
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
    fn answer_with_text(
        &mut self,
        request_id: String,
        question_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).text().trim().to_string();
        if text.is_empty() {
            self.notice = Some("Type the answer in the message box first.".into());
            cx.notify();
            return;
        }
        self.composer.update(cx, |input, cx| input.set_text("", cx));
        window.focus(&self.composer.focus_handle(cx));
        self.pick_answer(request_id, question_id, text, cx);
    }

    /// Asks for a folder and adds it as a project, then starts a draft thread in it.
    fn attach_files(&mut self, _: &AttachFiles, window: &mut Window, cx: &mut Context<Self>) {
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
    fn add_attachment(&mut self, path: std::path::PathBuf) {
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

    fn on_upload_url(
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

    fn remove_attachment(&mut self, key: u64, cx: &mut Context<Self>) {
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

    fn add_project(&mut self, _: &AddProject, window: &mut Window, cx: &mut Context<Self>) {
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

    fn new_thread_in(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.select_thread(None, window, cx);
        self.draft_project = Some(project_id);
        cx.notify();
    }

    fn rename_thread(&mut self, _: &RenameThread, window: &mut Window, cx: &mut Context<Self>) {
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

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = false;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    fn step_thread(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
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

    fn next_thread(&mut self, _: &NextThread, window: &mut Window, cx: &mut Context<Self>) {
        self.step_thread(1, window, cx);
    }

    fn previous_thread(&mut self, _: &PreviousThread, window: &mut Window, cx: &mut Context<Self>) {
        self.step_thread(-1, window, cx);
    }

    fn focus_composer(&mut self, _: &FocusComposer, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.composer.focus_handle(cx));
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    fn toggle_shortcuts(&mut self, _: &ToggleShortcuts, _: &mut Window, cx: &mut Context<Self>) {
        self.shortcuts_visible = !self.shortcuts_visible;
        cx.notify();
    }

    fn stop_thread(&mut self, _: &StopThread, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(thread), Some(rpc)) = (self.current_thread(), &self.rpc)
            && thread.is_working()
        {
            rpc.dispatch("Stop", protocol::stop_thread(&thread.id));
            self.notice = Some("Stopping…".into());
            cx.notify();
        }
    }

    fn archive_thread(&mut self, _: &ArchiveThread, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread_id) = self.selected_thread.clone() else {
            return;
        };
        let Some(rpc) = self.rpc.clone() else { return };
        let next = self.neighbor_of(&thread_id);
        rpc.dispatch("Archive", protocol::archive_thread(&thread_id));
        self.threads.remove(&thread_id);
        self.select_thread(next, window, cx);
    }

    fn reload_config(&mut self, _: &ReloadConfig, window: &mut Window, cx: &mut Context<Self>) {
        let keymap_error = crate::keymap::load(cx);
        let theme = Theme::load();
        let theme_error = theme.load_error.clone();
        cx.set_global(theme);
        self.notice = Some(
            [keymap_error, theme_error]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
        )
        .filter(|n| !n.is_empty())
        .or(Some("Reloaded keymap.json and theme.json".into()));
        window.refresh();
        cx.notify();
    }

    fn open_config_folder(&mut self, _: &OpenConfigFolder, _: &mut Window, cx: &mut Context<Self>) {
        let dir = config::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        cx.reveal_path(&dir);
    }

    /// Starts the bundled server first when the saved connection points at this machine.
    fn start_server_and_connect(
        &mut self,
        connection: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !local::is_local(&connection) || std::env::var_os("T3_SERVER_URL").is_some() {
            self.connect(connection, window, cx);
            return;
        }
        self.status = Status::Connecting;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { local::prepare(connection) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(connection) => this.connect(connection, window, cx),
                Err(error) => {
                    this.status = Status::NeedsPairing(Some(format!("{error:#}")));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts the server on this machine if needed and pairs with it.
    fn pair_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Pairing | Status::PairingLocal) {
            return;
        }
        self.status = Status::PairingLocal;
        cx.notify();
        let task = cx.background_executor().spawn(async move { local::pair() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(connection) => this.connect(connection, window, cx),
                Err(error) => {
                    this.status = Status::NeedsPairing(Some(format!("{error:#}")));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn disconnect(&mut self, _: &Disconnect, window: &mut Window, cx: &mut Context<Self>) {
        config::forget_connection();
        self.rpc = None;
        self._rpc_task = None;
        self.projects.clear();
        self.threads.clear();
        self.selected_thread = None;
        self.messages.clear();
        self.status = Status::NeedsPairing(None);
        window.focus(&self.pair_input.focus_handle(cx));
        cx.notify();
    }

    // Rendering

    fn render_pairing(
        &self,
        message: Option<&str>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.status == Status::Pairing;
        let finding = self.status == Status::PairingLocal;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.background)
            .child(
                div()
                    .w(px(520.))
                    .p_6()
                    .rounded_xl()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Connect to a server"))
                    .child(div().text_color(p.muted).child(
                        "YATT runs its own server on this computer, so there is nothing else to install.",
                    ))
                    .child(
                        div().flex().items_center().gap_2().child(
                            button(
                                "pair-local",
                                if finding {
                                    "Starting the server on this computer…".to_string()
                                } else {
                                    "Start the server on this computer".to_string()
                                },
                                p,
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.pair_local(window, cx)
                            })),
                        ),
                    )
                    .child(div().text_color(p.muted).child(
                        "For a server on another machine, create a pairing link there (`yatt-server auth pairing create`, or `t3 pair` for T3 Code), then paste the link here and press Enter.",
                    ))
                    .child(input_box(self.pair_input.clone(), p))
                    .when(busy, |el| el.child(div().text_color(p.muted).child("Pairing…")))
                    .when_some(message.map(str::to_owned), |el, message| {
                        el.child(div().text_color(p.danger).child(message))
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .child(format!("Settings folder: {}", config::config_dir().display())),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
                    let dot: Option<Hsla> = if thread.needs_attention() {
                        Some(p.danger)
                    } else if thread.is_working() {
                        Some(p.working)
                    } else {
                        None
                    };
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
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .when_some(dot, |el, color| el.bg(color)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(if thread.title.is_empty() {
                                        "Untitled".to_string()
                                    } else {
                                        thread.title.clone()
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
                    .child(status)
                    .child(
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
                    ),
            )
            .into_any_element()
    }

    fn render_header(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
                el.child(chip("Needs your answer below", p.danger, p))
            })
            .when(working, |el| el.child(chip("Working…", p.working, p)))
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
                    button(
                        "diff",
                        format!("Changes  {}", window.keystroke_text_for(&ToggleDiff)),
                        p,
                    )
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

    fn render_messages(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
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

    fn render_requests(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut cards = div().flex().flex_col().gap_2();
        let mut any = false;
        for request in self.waiting_requests() {
            any = true;
            let request_id = request.request_id.clone().unwrap_or_default();
            let mut card = div()
                .px_4()
                .py_3()
                .rounded_xl()
                .border_1()
                .border_color(p.danger)
                .bg(p.surface)
                .flex()
                .flex_col()
                .gap_2();
            if request.is_question() {
                let picked = self.picked_answers.get(&request_id);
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
                        options = options.child(
                            dynamic_button(
                                format!("answer-{}-{}-{}", request_id, question.id, option.label),
                                if option.description.is_empty() {
                                    option.label.clone()
                                } else {
                                    format!("{} · {}", option.label, option.description)
                                },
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
                            "Answer with the message box".into(),
                            p,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.answer_with_text(rid.clone(), qid.clone(), window, cx)
                            },
                        )),
                    );
                    card = card
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(
                            if question.header.is_empty() {
                                question.question.clone()
                            } else {
                                format!("{}: {}", question.header, question.question)
                            },
                        ))
                        .child(options);
                }
            } else {
                let what = match request.request_kind.as_deref() {
                    Some("command") => "The agent wants to run a command",
                    Some("file-change") | Some("file_change") => "The agent wants to change files",
                    _ => "The agent asks for approval",
                };
                let mut buttons = div().flex().gap_1();
                for (label, decision) in [
                    ("Approve", "accept"),
                    ("Approve for this session", "acceptForSession"),
                    ("Decline", "decline"),
                ] {
                    let rid = request_id.clone();
                    buttons = buttons.child(
                        dynamic_button(format!("{decision}-{request_id}"), label.into(), p)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.respond_approval(rid.clone(), decision, cx)
                            })),
                    );
                }
                card = card
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(what))
                    .when_some(request.prompt.clone(), |el, prompt| {
                        el.child(div().text_color(p.muted).child(prompt))
                    })
                    .child(buttons);
            }
            cards = cards.child(card);
        }
        any.then(|| div().px_8().pt_2().child(cards).into_any_element())
    }

    /// What a first run needs: the server, an agent CLI, and a project. Shown on the empty
    /// screen so a missing piece says what to do about it.
    fn render_setup(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = |ok: Option<bool>, title: String, detail: Option<String>| {
            let (mark, color) = match ok {
                Some(true) => ("✓", p.text),
                Some(false) => ("✕", p.danger),
                None => ("…", p.muted),
            };
            div()
                .flex()
                .gap_2()
                .child(div().w(px(16.)).text_color(color).child(mark))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().child(title))
                        .when_some(detail, |el, d| {
                            el.child(div().text_xs().text_color(p.muted).child(d))
                        }),
                )
        };
        let mut card = div()
            .mt_6()
            .w(px(520.))
            .px_4()
            .py_3()
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .text_sm()
            .flex()
            .flex_col()
            .gap_2();
        let server = self.server_url.clone().unwrap_or_default();
        card = card.child(row(
            Some(true),
            if self.server_is_local {
                "Server running on this computer".into()
            } else {
                "Connected to a server".into()
            },
            (!server.is_empty()).then_some(server),
        ));
        match &self.providers {
            None if self.providers_loading => {
                card = card.child(row(
                    None,
                    "Looking for Codex CLI and Claude Code…".into(),
                    None,
                ));
            }
            None => {}
            Some(list) => {
                for provider in list {
                    let title = if provider.installed {
                        format!(
                            "{} {}",
                            provider.label,
                            provider.version.clone().unwrap_or_default()
                        )
                    } else {
                        format!("{} not found", provider.label)
                    };
                    let detail = if provider.installed {
                        None
                    } else {
                        let mut d = provider.message.clone().unwrap_or_default();
                        if let Some(url) = &provider.install_url {
                            d = format!("{d} Install: {url}");
                        }
                        Some(d)
                    };
                    card = card.child(row(Some(provider.installed), title, detail));
                }
            }
        }
        let has_project = self.projects.iter().any(|p| p.archived_at.is_none());
        card = card.child(row(
            Some(has_project),
            if has_project {
                "Project added".into()
            } else {
                "Add a project folder".into()
            },
            (!has_project).then(|| "Add in the sidebar, or Cmd-Shift-O.".into()),
        ));
        card = card.child(
            div()
                .flex()
                .gap_2()
                .child(
                    button("setup-recheck", "Check again".into(), p)
                        .text_xs()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.refresh_providers();
                            cx.notify();
                        })),
                )
                .when(!has_project, |el| {
                    el.child(
                        button("setup-add-project", "Add project".into(), p)
                            .text_xs()
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.add_project(&AddProject, window, cx)
                            })),
                    )
                }),
        );
        card.into_any_element()
    }

    /// The models a new thread can start on, by provider; a missing provider's models are
    /// shown but cannot be picked.
    fn render_model_menu(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let current = self.new_thread_model();
        let mut menu = div().flex().flex_col().gap_1().text_sm();
        let mut last_instance = "";
        for (instance, model, label) in protocol::MODEL_CHOICES {
            let usable = self.provider_usable(instance);
            if *instance != last_instance {
                last_instance = instance;
                let status = self
                    .providers
                    .as_ref()
                    .and_then(|list| list.iter().find(|pr| pr.instance_id == *instance));
                let note = match status {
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
                                this.model_menu_open = false;
                                this.set_new_thread_model(selection.clone(), cx);
                            }))
                    })
                    .when(!usable, |el| el.text_color(p.muted))
                    .child(format!("{}{label}", if selected { "✓ " } else { "" })),
            );
        }
        menu.into_any_element()
    }

    fn render_composer(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let hint = format!(
            "Enter to send · {} new thread · {} rename · {} shortcuts",
            window.keystroke_text_for(&NewThread),
            window.keystroke_text_for(&RenameThread),
            window.keystroke_text_for(&ToggleShortcuts),
        );
        // An open thread shows its own model; a new thread shows the one it will start on,
        // which a click or the CycleModel key changes.
        let model = match self.current_thread() {
            Some(thread) => {
                let label = thread
                    .model_selection
                    .as_ref()
                    .map(protocol::model_label)
                    .unwrap_or_else(|| "Default model".into());
                let label = match (&thread.worktree_path, &thread.branch) {
                    (Some(_), Some(branch)) => format!("{label} · worktree {branch}"),
                    (Some(_), None) => format!("{label} · worktree"),
                    _ => label,
                };
                div().text_color(p.muted).child(label).into_any_element()
            }
            None => {
                let keys = window.keystroke_text_for(&CycleModel);
                let label = protocol::model_label(&self.new_thread_model());
                let label = if keys.is_empty() {
                    label
                } else {
                    format!("{label} · {keys}")
                };
                let place = if self.new_thread_worktree {
                    "New worktree"
                } else {
                    "Project folder"
                };
                let place_keys = window.keystroke_text_for(&ToggleWorktree);
                let place = if place_keys.is_empty() {
                    place.to_string()
                } else {
                    format!("{place} · {place_keys}")
                };
                div()
                    .flex()
                    .gap_2()
                    .child(
                        dynamic_button(
                            "model-picker".into(),
                            format!("{label} {}", if self.model_menu_open { "▴" } else { "▾" }),
                            p,
                        )
                        .text_xs()
                        .when(self.model_menu_open, |el| el.bg(p.row_selected))
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.model_menu_open = !this.model_menu_open;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        dynamic_button("worktree-picker".into(), place, p)
                            .text_xs()
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_worktree(&ToggleWorktree, window, cx)
                            })),
                    )
                    .into_any_element()
            }
        };
        let attach_keys = window.keystroke_text_for(&AttachFiles);
        let attach_label = if attach_keys.is_empty() {
            "Attach".to_string()
        } else {
            format!("Attach · {attach_keys}")
        };
        let attach = dynamic_button("attach-files".into(), attach_label, p)
            .text_xs()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.attach_files(&AttachFiles, window, cx)
            }));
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
                    .when(
                        self.model_menu_open && self.current_thread().is_none(),
                        |el| el.child(self.render_model_menu(p, cx)),
                    )
                    .when(!self.attachments.is_empty(), |el| el.child(chips))
                    .child(self.composer.clone())
                    .child(div().flex().child(attach)),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().flex().items_center().gap_3().child(model).child(hint))
                    .when_some(self.notice.clone(), |el, notice| el.child(notice)),
            )
            .into_any_element()
    }

    fn render_diff(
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

    fn render_shortcuts(&self, p: Palette, window: &Window) -> AnyElement {
        let mut rows = div().flex().flex_col().gap_1();
        for (label, action) in listed_actions() {
            let keys = window.keystroke_text_for(action.as_ref());
            rows = rows.child(div().flex().justify_between().gap_6().child(label).child(
                div().text_color(p.muted).child(if keys.is_empty() {
                    "unbound".to_string()
                } else {
                    keys
                }),
            ));
        }
        div()
            .absolute()
            .top(px(64.))
            .right(px(24.))
            .w(px(360.))
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Shortcuts"))
            .child(rows)
            .child(div().text_xs().text_color(p.muted).child(format!(
                "Change them in {}",
                config::config_file("keymap.json").display()
            )))
            .into_any_element()
    }
}

fn input_box(input: Entity<TextInput>, p: Palette) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.background)
        .child(input)
}

fn chip(label: &'static str, color: Hsla, p: Palette) -> impl IntoElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_full()
        .text_xs()
        .border_1()
        .border_color(color)
        .text_color(color)
        .bg(p.background)
        .child(label)
}

fn dynamic_button(id: String, label: String, p: Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .border_color(p.border)
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
}

fn button(id: &'static str, label: String, p: Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .border_color(p.border)
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(window, cx);
        let theme = cx.global::<Theme>();
        let ui_font = theme.ui_font.clone();
        let font_size = theme.font_size;

        let root = div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_thread))
            .on_action(cx.listener(Self::add_project))
            .on_action(cx.listener(Self::cycle_model))
            .on_action(cx.listener(Self::toggle_worktree))
            .on_action(cx.listener(Self::attach_files))
            .on_action(cx.listener(Self::rename_thread))
            .on_action(cx.listener(Self::next_thread))
            .on_action(cx.listener(Self::previous_thread))
            .on_action(cx.listener(Self::focus_composer))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_diff))
            .on_action(cx.listener(Self::toggle_diff_scope))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::clear_terminal))
            .on_action(cx.listener(Self::toggle_shortcuts))
            .on_action(cx.listener(Self::stop_thread))
            .on_action(cx.listener(Self::archive_thread))
            .on_action(cx.listener(Self::toggle_settled))
            .on_action(cx.listener(Self::move_to_section))
            .on_action(cx.listener(Self::toggle_section))
            .on_action(cx.listener(Self::toggle_settled_section))
            .on_action(cx.listener(Self::open_pull_request))
            .on_action(cx.listener(Self::reload_config))
            .on_action(cx.listener(Self::open_config_folder))
            .on_action(cx.listener(Self::disconnect))
            .size_full()
            .relative()
            .bg(p.background)
            .text_color(p.text)
            .text_size(px(font_size))
            .when_some(ui_font, |el, font| el.font_family(font));

        let pairing_message = match &self.status {
            Status::NeedsPairing(message) => Some(message.clone()),
            Status::Pairing | Status::PairingLocal => Some(None),
            _ => None,
        };
        if let Some(message) = pairing_message {
            return root.child(self.render_pairing(message.as_deref(), p, cx));
        }

        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_header(p, window, cx))
            .child(self.render_messages(p, cx))
            .children(self.render_requests(p, cx))
            .child(self.render_composer(p, window, cx))
            .children(self.render_terminal(p, window, cx));

        root.child(
            div()
                .size_full()
                .flex()
                .when(self.sidebar_visible, |el| {
                    el.child(self.render_sidebar(p, window, cx))
                })
                .child(main)
                .when_some(self.diff.as_ref(), |el, diff| {
                    el.child(self.render_diff(diff, p, window, cx))
                }),
        )
        .when(self.shortcuts_visible, |el| {
            el.child(self.render_shortcuts(p, window))
        })
    }
}
