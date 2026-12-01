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
                .is_none_or(|p| p.installed),
        }
    }

    pub(super) fn any_provider_usable(&self) -> bool {
        match &self.providers {
            None => true,
            Some(list) => list.is_empty() || list.iter().any(|p| p.installed),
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
        window.focus(&self.pair_input.focus_handle(cx));
        cx.notify();
    }

    // Rendering

    pub(super) fn render_pairing(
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

    /// What a first run needs: the server, an agent CLI, and a project. Shown on the empty
    /// screen so a missing piece says what to do about it.
    pub(super) fn render_setup(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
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
}
