use super::*;

impl Workspace {
    /// Asks the server which agent CLIs it can run.
    pub(super) fn refresh_providers(&mut self) {
        let Some(rpc) = &self.rpc else { return };
        self.providers_loading = true;
        rpc.query(
            "providers",
            protocol::method::GET_PROVIDERS,
            serde_json::json!({}),
        );
    }

    pub(super) fn on_providers(&mut self, result: Result<serde_json::Value, String>) {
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
    pub(super) fn provider_usable(&self, instance: &str) -> bool {
        match &self.providers {
            None => true,
            Some(list) => list
                .iter()
                .find(|p| p.instance_id == instance)
                .is_none_or(|p| p.installed && p.signed_in != Some(false)),
        }
    }

    pub(super) fn any_provider_usable(&self) -> bool {
        match &self.providers {
            None => true,
            Some(list) => {
                list.is_empty()
                    || list
                        .iter()
                        .any(|p| p.installed && p.signed_in != Some(false))
            }
        }
    }

    pub(super) fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Starts the bundled server first when the saved connection points at this machine.
    pub(super) fn start_server_and_connect(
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
    pub(super) fn pair_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn disconnect(
        &mut self,
        _: &Disconnect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        config::forget_connection();
        self.rpc = None;
        self._rpc_task = None;
        self.projects.clear();
        self.threads.clear();
        self.selected_thread = None;
        self.messages.clear();
        self.status = Status::NeedsPairing(None);
        self.first_run = true;
        self.remote_open = true;
        window.focus(&self.pair_input.focus_handle(cx));
        cx.notify();
    }

    /// Which onboarding step to show instead of the thread screen, if any. The server step
    /// shows until a server answers; the agent and project steps show while the server has
    /// no project yet, so a server that is already in use goes straight to its threads.
    pub(super) fn onboarding_step(&self) -> Option<Step> {
        match &self.status {
            Status::NeedsPairing(_) | Status::Pairing | Status::PairingLocal => {
                return Some(Step::Server);
            }
            Status::Connecting | Status::Disconnected(_) | Status::Connected
                if self.first_run && !self.shell_synced =>
            {
                return Some(Step::Server);
            }
            _ => {}
        }
        if !self.shell_synced || self.projects.iter().any(|p| p.archived_at.is_none()) {
            return None;
        }
        let all_ready = self
            .providers
            .as_ref()
            .is_some_and(|list| list.iter().all(|p| self.provider_usable(&p.instance_id)));
        let loading = self.providers.is_none() && self.providers_loading;
        if loading || !self.any_provider_usable() || (!self.agents_continued && !all_ready) {
            Some(Step::Agents)
        } else {
            Some(Step::Project)
        }
    }

    fn copy_command(&mut self, command: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()));
        self.copied_command = Some(command);
        cx.notify();
    }

    pub(super) fn render_onboarding(
        &self,
        step: Step,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let done = |s: Step| (s as u8) < (step as u8);
        let server_note = match &self.status {
            Status::NeedsPairing(Some(_)) => "Could not start".to_string(),
            Status::Connected if done(Step::Server) && !self.server_is_local => {
                "Connected".to_string()
            }
            _ if done(Step::Server) => "Running on this computer".to_string(),
            _ => "Starting…".to_string(),
        };
        let agents_note = match &self.providers {
            Some(list) if done(Step::Server) => {
                let ready = list
                    .iter()
                    .filter(|p| self.provider_usable(&p.instance_id))
                    .count();
                format!("{ready} of {} ready", list.len())
            }
            _ => "Codex CLI or Claude Code".to_string(),
        };
        let steps = div()
            .w(px(240.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .px_5()
            .py_8()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Welcome to YATT"),
            )
            .child(step_row(1, "Server", server_note, Step::Server, step, p))
            .child(step_row(2, "Agents", agents_note, Step::Agents, step, p))
            .child(step_row(
                3,
                "Project",
                "Pick a folder".to_string(),
                Step::Project,
                step,
                p,
            ))
            .child(div().flex_1())
            .when(step == Step::Server, |el| {
                el.child(
                    div()
                        .id("remote-toggle")
                        .text_sm()
                        .whitespace_nowrap()
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(|s| s.text_color(p.text))
                        .child(if self.remote_open {
                            "Use this computer's server"
                        } else {
                            "Connect to another server…"
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.remote_open = !this.remote_open;
                            if this.remote_open {
                                window.focus(&this.pair_input.focus_handle(cx));
                            }
                            cx.notify();
                        })),
                )
            });
        let body = match step {
            Step::Server if self.remote_open => self.render_remote_step(p),
            Step::Server => self.render_server_step(p, cx),
            Step::Agents => self.render_agents_step(p, cx),
            Step::Project => self.render_project_step(p, window, cx),
        };
        div()
            .size_full()
            .flex()
            .bg(p.background)
            .child(steps)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_10()
                    .py_10()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(560.))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_server_step(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let failed = match &self.status {
            Status::NeedsPairing(Some(error)) => Some(error.clone()),
            _ => None,
        };
        let idle = matches!(self.status, Status::NeedsPairing(None));
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title("Start YATT's server"))
            .child(div().text_color(p.muted).child(
                "YATT runs a small server on this computer that starts the agents and keeps your threads. There is nothing else to install.",
            ));
        if let Some(error) = failed {
            col = col
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(p.danger)
                        .text_sm()
                        .text_color(p.danger)
                        .child(error),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            primary_button("server-retry", "Try again".into(), p).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.pair_local(window, cx)
                                }),
                            ),
                        )
                        .child(
                            button("server-log", "Open settings folder".into(), p).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.open_config_folder(&OpenConfigFolder, window, cx)
                                }),
                            ),
                        ),
                )
                .child(div().text_sm().text_color(p.muted).child(format!(
                    "The server's output is in {}",
                    config::config_file("server.log").display()
                )));
        } else if idle {
            col = col.child(div().flex().child(
                primary_button("pair-local", "Start the server".into(), p).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.pair_local(window, cx)),
                ),
            ));
        } else {
            col = col.child(
                div()
                    .text_color(p.muted)
                    .child("Starting the server on this computer…"),
            );
        }
        col.into_any_element()
    }

    fn render_remote_step(&self, p: Palette) -> AnyElement {
        let error = match &self.status {
            Status::NeedsPairing(Some(error)) => Some(error.clone()),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title("Connect to another server"))
            .child(div().text_color(p.muted).child(
                "On the computer that runs the server, create a pairing link with `yatt-server auth pairing create` (or `t3 pair` for T3 Code). Paste the link here and press Enter.",
            ))
            .child(input_box(self.pair_input.clone(), p))
            .when(self.status == Status::Pairing, |el| {
                el.child(div().text_color(p.muted).child("Pairing…"))
            })
            .when_some(error, |el, error| {
                el.child(div().text_sm().text_color(p.danger).child(error))
            })
            .into_any_element()
    }

    fn render_agents_step(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title("Set up a coding agent"))
            .child(div().text_color(p.muted).child(
                "YATT runs Codex CLI or Claude Code on this computer. One of them is enough to start.",
            ));
        let Some(list) = &self.providers else {
            return col
                .child(
                    div()
                        .text_color(p.muted)
                        .child("Looking for Codex CLI and Claude Code…"),
                )
                .into_any_element();
        };
        for provider in list {
            col = col.child(self.render_agent_card(provider, p, cx));
        }
        let ready: Vec<&str> = list
            .iter()
            .filter(|pr| self.provider_usable(&pr.instance_id))
            .map(|pr| pr.label.as_str())
            .collect();
        let continue_label = match ready.as_slice() {
            [only] if ready.len() < list.len() => format!("Continue with {only}"),
            _ => "Continue".to_string(),
        };
        let checking = self.providers_loading;
        col.child(
            div()
                .flex()
                .gap_2()
                .child(
                    button(
                        "agents-recheck",
                        if checking {
                            "Checking…"
                        } else {
                            "Check again"
                        }
                        .into(),
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.refresh_providers();
                        cx.notify();
                    })),
                )
                .when(!ready.is_empty(), |el| {
                    el.child(
                        primary_button("agents-continue", continue_label, p).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.agents_continued = true;
                                cx.notify();
                            },
                        )),
                    )
                }),
        )
        .into_any_element()
    }

    fn render_agent_card(
        &self,
        provider: &protocol::ProviderStatus,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let usable = self.provider_usable(&provider.instance_id);
        let (mark, color) = if usable {
            ("✓", p.added)
        } else {
            ("✕", p.danger)
        };
        let heading = div()
            .flex()
            .gap_2()
            .items_baseline()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(provider.label.clone()),
            )
            .when_some(
                provider.version.clone().filter(|_| provider.installed),
                |el, v| el.child(div().text_sm().text_color(p.muted).child(v)),
            )
            .when_some(
                provider.install_url.clone().filter(|_| !provider.installed),
                |el, url| {
                    el.child(
                        div()
                            .id(SharedString::from(format!(
                                "guide-{}",
                                provider.instance_id
                            )))
                            .text_sm()
                            .text_color(p.muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.text))
                            .child("Install guide ↗")
                            .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&url)),
                    )
                },
            );
        let detail = if !provider.installed {
            // The server's messages mark commands with backticks, which read better as quotes.
            provider
                .message
                .clone()
                .map(|m| m.replace('`', "\""))
                .unwrap_or_else(|| {
                    format!(
                        "`{}` was not found. Install it, then sign in.",
                        provider.command
                    )
                })
        } else if provider.signed_in == Some(false) {
            "Installed, but not signed in. Run the command below in a terminal and sign in."
                .to_string()
        } else {
            match (&provider.account, provider.signed_in) {
                (Some(account), _) if !account.is_empty() => format!("Signed in · {account}"),
                (_, Some(true)) => "Signed in".to_string(),
                _ => "Installed".to_string(),
            }
        };
        let mut commands: Vec<(String, &str)> = Vec::new();
        if !provider.installed {
            if let Some(c) = provider.install_command.clone().filter(|c| !c.is_empty()) {
                commands.push((c, "Install"));
            }
        }
        if !usable {
            if let Some(c) = provider.login_command.clone().filter(|c| !c.is_empty()) {
                commands.push((c, "Sign in"));
            }
        }
        let id = provider.instance_id.clone();
        div()
            .px_4()
            .py_3()
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .flex()
            .gap_3()
            .child(div().w(px(14.)).text_color(color).child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading)
                    .child(div().text_sm().text_color(p.muted).child(detail))
                    .children(
                        commands
                            .into_iter()
                            .enumerate()
                            .map(|(i, (command, what))| {
                                let copied =
                                    self.copied_command.as_deref() == Some(command.as_str());
                                let copy = command.clone();
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div().w(px(52.)).text_xs().text_color(p.muted).child(what),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .bg(p.background)
                                            .text_sm()
                                            .when_some(
                                                cx.global::<Theme>().code_font.clone(),
                                                |el, font| el.font_family(font),
                                            )
                                            .child(command),
                                    )
                                    .child(
                                        dynamic_button(
                                            format!("copy-{id}-{i}"),
                                            if copied { "Copied" } else { "Copy" }.into(),
                                            p,
                                        )
                                        .text_xs()
                                        .on_click(
                                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.copy_command(copy.clone(), cx)
                                            }),
                                        ),
                                    )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_project_step(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keys = window.keystroke_text_for(&AddProject);
        let label = if keys.is_empty() {
            "Choose a folder…".to_string()
        } else {
            format!("Choose a folder…  {keys}")
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title("Add your first project"))
            .child(div().text_color(p.muted).child(
                "Pick the folder with your code. Agents work inside it, and in a git repository a thread can also run in a worktree of its own.",
            ))
            .child(
                div().flex().child(primary_button("onboarding-add-project", label, p).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_project(&AddProject, window, cx)
                    }),
                )),
            )
            .child(div().text_sm().text_color(p.muted).child(
                "You can add more projects later from the sidebar.",
            ))
            .into_any_element()
    }
}

/// The onboarding steps, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Server = 0,
    Agents = 1,
    Project = 2,
}

fn title(text: &'static str) -> impl IntoElement {
    div()
        .text_xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn step_row(
    number: u8,
    name: &'static str,
    note: String,
    this: Step,
    current: Step,
    p: Palette,
) -> impl IntoElement {
    let done = (this as u8) < (current as u8);
    let active = this == current;
    let badge = div()
        .size(px(22.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .border_1()
        .map(|el| {
            if done {
                el.bg(p.text)
                    .border_color(p.text)
                    .text_color(p.background)
                    .child("✓")
            } else if active {
                el.border_color(p.accent)
                    .text_color(p.accent)
                    .child(number.to_string())
            } else {
                el.border_color(p.border)
                    .text_color(p.muted)
                    .child(number.to_string())
            }
        });
    div().flex().gap_3().items_center().child(badge).child(
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .when(active, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .when(!active && !done, |el| el.text_color(p.muted))
                    .child(name),
            )
            .child(div().text_xs().text_color(p.muted).child(note)),
    )
}
