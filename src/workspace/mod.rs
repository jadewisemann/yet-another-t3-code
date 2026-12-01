//! The main window: sidebar of projects and threads, the open conversation, and the composer.
//!
//! `Workspace` holds the window's state; each screen and panel of the design
//! (docs/design.md) lives in a module of its own that adds the methods it needs:
//!
//! - `onboarding`: connecting to a server and the first-run checklist (S1)
//! - `sidebar`, `header`, `timeline`, `composer`: the thread screen (S2)
//! - `respond`: answering approvals and questions (S3)
//! - `review`: the changes panel and pull requests (S5)
//! - `terminal_dock`: the thread's terminal (S6)
//! - `shortcuts`: the shortcut list (S8)
//! - `store`: applying what the server streams to the state
//! - `ui`: small shared elements
//!
//! Commands themselves are listed in `crate::commands`.

mod composer;
mod header;
mod onboarding;
mod palette;
mod respond;
mod review;
mod settings;
mod shortcuts;
mod sidebar;
mod slash;
mod store;
mod terminal_dock;
mod timeline;
mod ui;

use self::composer::{ComposerMenu, PendingAttachment};
use self::review::{DiffState, DiffView, PullRequests};
use self::sidebar::SidebarState;
use self::ui::*;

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
    ShellStreamItem, ThreadShell, ThreadState, ThreadStreamItem, TurnLedger,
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

pub struct Workspace {
    focus_handle: FocusHandle,
    status: Status,
    rpc: Option<RpcHandle>,
    projects: Vec<ProjectShell>,
    threads: HashMap<String, ThreadShell>,
    shell_synced: bool,
    /// No connection was saved at launch, so the window starts on the onboarding steps.
    first_run: bool,
    /// The user went past the agent step with at least one agent ready.
    agents_continued: bool,
    /// The onboarding server step shows the pairing link field.
    remote_open: bool,
    /// The setup command last copied, to say so on its button.
    copied_command: Option<String>,
    selected_thread: Option<String>,
    /// Set while composing the first message of a new thread in this project.
    draft_project: Option<String>,
    /// The model new threads start on, once picked; otherwise the latest thread's.
    new_thread_model: Option<serde_json::Value>,
    /// A model picked for an open thread's next message: (thread id, selection).
    thread_model: Option<(String, serde_json::Value)>,
    /// New threads start in a git worktree of their own.
    new_thread_worktree: bool,
    messages: Vec<ConversationMessage>,
    messages_loaded: bool,
    /// Approvals and questions in the open thread, by turn item id.
    requests: Vec<RequestItem>,
    /// What the agent did in the open thread, in time order.
    activities: Vec<crate::activity::Activity>,
    /// Activity groups opened in the timeline, by their first activity's id.
    expanded_activity: HashSet<String>,
    /// The latest run of each thread that the user saw finish, by thread id.
    seen_runs: HashMap<String, String>,
    /// The approval card takes Enter, Option-Enter and Escape while it has focus.
    respond_focus: FocusHandle,
    /// The approval the card last took focus for.
    focused_request: Option<String>,
    /// Redraws once a second while the open thread runs, for the elapsed time.
    _ticker: Option<Task<()>>,
    /// Runs and checkpoints of the open thread, to know its latest turn.
    turns: TurnLedger,
    /// Set while the diff panel is open.
    diff: Option<DiffView>,
    /// The review panel takes J, K and Escape while it has focus.
    review_focus: FocusHandle,
    resizing_review: bool,
    /// Lines the open thread's last turn added and removed: (thread, turn, counts once known).
    change_stats: Option<(String, u64, Option<(usize, usize)>)>,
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
    /// The settings screen's page, while it is open.
    settings: Option<settings::SettingsPage>,
    settings_focus: FocusHandle,
    /// The server log as the Server page last read it.
    server_log: String,
    /// Quick open or the command palette, while it is open.
    palette: Option<palette::PaletteState>,
    /// The sidebar's right-click menu: the thread and where it opened.
    thread_menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    /// The toolbar menu open under the composer, if any.
    composer_menu: Option<ComposerMenu>,
    /// The selected row of the slash menu.
    slash_index: usize,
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
        let composer = cx.new(|cx| TextInput::multiline("Message the agent…", cx));
        let rename_input = cx.new(|cx| TextInput::new("Thread name", cx));
        let section_input =
            cx.new(|cx| TextInput::new("Section name (empty: no section, Tab: complete)", cx));
        let pair_input = cx.new(|cx| TextInput::new("http://127.0.0.1:3773/pair#token=…", cx));

        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submit => {
                        if !this.slash_submit(window, cx) {
                            this.send_composer(window, cx);
                        }
                    }
                    InputEvent::Changed => {
                        this.slash_index = 0;
                        cx.notify();
                    }
                    InputEvent::Up => this.slash_move(-1, cx),
                    InputEvent::Down => this.slash_move(1, cx),
                    InputEvent::Complete => this.slash_complete(cx),
                    InputEvent::Cancel => {
                        if this.composer_menu.take().is_none()
                            && this.composer.read(cx).text().starts_with('/')
                        {
                            this.composer.update(cx, |input, cx| input.set_text("", cx));
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &rename_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submit => this.commit_rename(window, cx),
                    InputEvent::Cancel => this.cancel_rename(window, cx),
                    InputEvent::Complete
                    | InputEvent::Changed
                    | InputEvent::Up
                    | InputEvent::Down => {}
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
                    InputEvent::Up | InputEvent::Down => {}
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
            first_run: false,
            agents_continued: false,
            remote_open: false,
            copied_command: None,
            selected_thread: None,
            draft_project: None,
            new_thread_model: None,
            thread_model: None,
            new_thread_worktree: false,
            messages: Vec::new(),
            messages_loaded: false,
            requests: Vec::new(),
            activities: Vec::new(),
            expanded_activity: HashSet::new(),
            seen_runs: HashMap::new(),
            respond_focus: cx.focus_handle(),
            focused_request: None,
            _ticker: None,
            turns: TurnLedger::default(),
            diff: None,
            review_focus: cx.focus_handle(),
            resizing_review: false,
            change_stats: None,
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
            settings: None,
            settings_focus: cx.focus_handle(),
            server_log: String::new(),
            palette: None,
            thread_menu: None,
            composer_menu: None,
            slash_index: 0,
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
                this.first_run = true;
                this.pair_local(window, cx);
            }
        }
        this
    }

    fn connect(&mut self, connection: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded();
        self.server_is_local = local::is_local(&connection);
        self.server_url = Some(connection.server_url.trim_end_matches('/').to_string());
        let rpc = rpc::start(connection, tx);
        // A new connection (after a restart) follows the thread that is open.
        if self.selected_thread.is_some() {
            rpc.subscribe_thread(self.selected_thread.clone());
        }
        self.rpc = Some(rpc);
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
            self.activities.clear();
            self.requests.clear();
            self.messages_loaded = false;
            self.turns = TurnLedger::default();
            self.refresh_diff();
            self.refresh_pull_requests();
            self.refresh_change_stats();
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
        self.mark_seen();
        window.focus(&self.composer.focus_handle(cx));
        self.focused_request = None;
        self.focus_request(window, cx);
        self.sync_ticker(cx);
        cx.notify();
    }

    // Actions

    fn new_thread(&mut self, _: &NewThread, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.current_project_id();
        self.select_thread(None, window, cx);
        self.draft_project = project;
        cx.notify();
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
            .on_action(cx.listener(Self::approve_request))
            .on_action(cx.listener(Self::approve_for_session))
            .on_action(cx.listener(Self::decline_request))
            .on_action(cx.listener(Self::next_waiting))
            .on_action(cx.listener(Self::quick_open))
            .on_action(cx.listener(Self::toggle_settings))
            .on_action(cx.listener(Self::next_file))
            .on_action(cx.listener(Self::previous_file))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    this.resize_review(event.position.x, window, cx)
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, _, _| this.end_review_resize()),
            )
            .on_action(cx.listener(Self::command_palette))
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

        if let Some(step) = self.onboarding_step() {
            return root.child(self.render_onboarding(step, p, window, cx));
        }

        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_header(p, window, cx))
            .child(self.render_messages(p, cx))
            .children(self.render_requests(p, window, cx))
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
        .when_some(self.settings, |el, page| {
            el.child(self.render_settings(page, p, window, cx))
        })
        .children(self.render_thread_menu(p, window, cx))
        .children(self.render_palette(p, window, cx))
    }
}
