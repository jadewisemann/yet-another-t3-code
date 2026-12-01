//! The settings screen (S7): agents, the server, keys and appearance. The JSON files in the
//! config folder stay the source of truth; this screen shows what they hold, changes what it
//! can, and opens the files for the rest.

use super::*;
use crate::commands::COMMANDS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Agents,
    Server,
    Keymap,
    Appearance,
}

impl SettingsPage {
    const ALL: [SettingsPage; 4] = [Self::Agents, Self::Server, Self::Keymap, Self::Appearance];

    fn title(self) -> &'static str {
        match self {
            Self::Agents => "Agents",
            Self::Server => "Server",
            Self::Keymap => "Keymap",
            Self::Appearance => "Appearance",
        }
    }
}

/// The last lines of the bundled server's log.
fn read_server_log() -> String {
    let text = std::fs::read_to_string(config::config_file("server.log")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(80);
    lines[start..].join("\n")
}

impl Workspace {
    pub(super) fn toggle_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.take().is_some() {
            window.focus(&self.composer.focus_handle(cx));
        } else {
            self.open_settings_page(SettingsPage::Agents, window, cx);
        }
        cx.notify();
    }

    fn open_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = Some(page);
        self.palette = None;
        self.shortcuts_visible = false;
        match page {
            SettingsPage::Agents => self.refresh_providers(),
            SettingsPage::Server => self.server_log = read_server_log(),
            _ => {}
        }
        window.focus(&self.settings_focus);
        cx.notify();
    }

    /// Stops the server this app started and starts it again, then reconnects.
    fn restart_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = config::load_connection() else {
            return;
        };
        self.rpc = None;
        self._rpc_task = None;
        self.status = Status::Connecting;
        self.notice = Some("Restarting the server…".into());
        let task = cx.background_executor().spawn(async move {
            local::stop_server();
            local::prepare(connection)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(connection) => {
                        this.notice = Some("Server restarted.".into());
                        this.connect(connection, window, cx);
                        // The settings screen keeps the keyboard.
                        window.focus(&this.settings_focus);
                    }
                    Err(error) => this.status = Status::NeedsPairing(Some(format!("{error:#}"))),
                }
                this.server_log = read_server_log();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open_config(&self, name: &str, cx: &mut Context<Self>) {
        let path = config::config_file(name);
        if !path.exists() {
            let _ = std::fs::create_dir_all(config::config_dir());
            let _ = std::fs::write(
                &path,
                if name == "keymap.json" {
                    "[]\n"
                } else {
                    "{}\n"
                },
            );
        }
        cx.open_url(&format!("file://{}", path.display()));
    }

    pub(super) fn render_settings(
        &self,
        page: SettingsPage,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut nav = div()
            .w(px(180.))
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .gap_0p5()
            .border_r_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            );
        for item in SettingsPage::ALL {
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("settings-{}", item.title())))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(item == page, |el| el.bg(p.row_selected))
                    .when(item != page, |el| el.hover(|s| s.bg(p.row_hover)))
                    .child(item.title())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_settings_page(item, window, cx)
                    })),
            );
        }
        nav = nav.child(div().flex_1()).child(
            div()
                .id("settings-folder")
                .px_2()
                .py_1()
                .text_xs()
                .text_color(p.muted)
                .cursor_pointer()
                .hover(|s| s.text_color(p.text))
                .child("Open the config folder")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_config_folder(&OpenConfigFolder, window, cx)
                })),
        );
        let body = match page {
            SettingsPage::Agents => self.render_agents_page(p, cx),
            SettingsPage::Server => self.render_server_page(p, cx),
            SettingsPage::Keymap => self.render_keymap_page(p, window, cx),
            SettingsPage::Appearance => self.render_appearance_page(p, cx),
        };
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.settings_focus)
            .absolute()
            .inset_0()
            .flex()
            .bg(p.background)
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(52.))
                            .px_6()
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .flex_1()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(page.title()),
                            )
                            .child(
                                button(
                                    "settings-close",
                                    with_keys("Close".into(), "escape".into()),
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, window, cx| {
                                        this.toggle_settings(&OpenSettings, window, cx)
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-body")
                            .flex_1()
                            .overflow_y_scroll()
                            .px_6()
                            .py_5()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_agents_page(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut page = div().max_w(px(720.)).flex().flex_col().gap_4();
        let card = || {
            div()
                .px_4()
                .py_3()
                .rounded_xl()
                .border_1()
                .border_color(p.border)
                .bg(p.surface)
                .flex()
                .flex_col()
                .gap_1p5()
        };
        match &self.providers {
            None if self.providers_loading => {
                page = page.child(div().text_color(p.muted).child("Checking the agents…"))
            }
            None => {
                page = page.child(
                    div()
                        .text_color(p.muted)
                        .child("This server does not report its agents (T3 Code itself does not)."),
                )
            }
            Some(list) => {
                for provider in list {
                    let usable = provider.installed && provider.signed_in != Some(false);
                    let state = if !provider.installed {
                        "Not installed".to_string()
                    } else {
                        match (provider.signed_in, &provider.account) {
                            (Some(true), Some(account)) => format!("Signed in as {account}"),
                            (Some(true), None) => "Signed in".into(),
                            (Some(false), _) => "Not signed in".into(),
                            (None, _) => "Sign-in state unknown".into(),
                        }
                    };
                    let mut rows = card()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(8.)).rounded_full().bg(if usable {
                                    p.added
                                } else {
                                    p.danger
                                }))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(provider.label.clone()),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(p.muted)
                                        .child(provider.version.clone().unwrap_or_default()),
                                ),
                        )
                        .child(div().text_sm().child(state));
                    let detail = |label: &str, value: String| {
                        div()
                            .flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .w(px(90.))
                                    .flex_none()
                                    .text_color(p.muted)
                                    .child(label.to_string()),
                            )
                            .child(div().min_w_0().overflow_hidden().child(value))
                    };
                    rows = rows.child(detail(
                        "Command",
                        provider
                            .binary_path
                            .clone()
                            .unwrap_or_else(|| provider.command.clone()),
                    ));
                    if let Some(message) = provider.message.clone().filter(|m| !m.is_empty()) {
                        rows = rows.child(detail("Note", message));
                    }
                    for (command, label) in self.setup_commands(provider) {
                        rows = rows.child(self.render_copy_command(command, label, p, cx));
                    }
                    page = page.child(rows);
                }
            }
        }
        page = page.child(
            div().flex().child(
                button(
                    "settings-check-agents",
                    if self.providers_loading {
                        "Checking…".into()
                    } else {
                        "Check again".into()
                    },
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.refresh_providers();
                    cx.notify();
                })),
            ),
        );
        // What a new thread starts on.
        let current = self.new_thread_model();
        let mut models = div().flex().flex_wrap().gap_1p5();
        for (instance, model, label) in protocol::MODEL_CHOICES {
            let usable = self.provider_usable(instance);
            let selected = protocol::selection_instance(&current) == *instance
                && current.get("model").and_then(|m| m.as_str()) == Some(*model);
            let selection = protocol::model_selection(instance, model);
            models = models.child(
                dynamic_button(
                    format!("settings-model-{instance}-{model}"),
                    label.to_string(),
                    p,
                )
                .text_sm()
                .when(selected, |el| el.bg(p.row_selected).border_color(p.accent))
                .when(!usable, |el| el.text_color(p.muted).cursor_default())
                .when(usable, |el| {
                    el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_new_thread_model(selection.clone(), cx)
                    }))
                }),
            );
        }
        let place = |id: &'static str, label: &'static str, worktree: bool| {
            dynamic_button(id.into(), label.into(), p)
                .text_sm()
                .when(self.new_thread_worktree == worktree, |el| {
                    el.bg(p.row_selected).border_color(p.accent)
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.new_thread_worktree = worktree;
                    cx.notify();
                }))
        };
        page.child(
            div()
                .mt_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("New threads"))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.muted)
                        .child("The model and folder a new thread starts with, until you quit. Without a choice here, a new thread reuses the project's last model."),
                )
                .child(models)
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .child(place("settings-folder-project", "Project folder", false))
                        .child(place("settings-folder-worktree", "New worktree", true)),
                ),
        )
        .into_any_element()
    }

    fn render_server_page(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let code_font = cx.global::<Theme>().code_font.clone();
        let status = match &self.status {
            Status::Connected => "Connected".to_string(),
            Status::Connecting => "Connecting…".to_string(),
            Status::Disconnected(reason) => format!("Reconnecting ({reason})"),
            Status::Pairing | Status::PairingLocal => "Pairing…".to_string(),
            Status::NeedsPairing(Some(reason)) => format!("Not connected: {reason}"),
            Status::NeedsPairing(None) => "Not connected".to_string(),
        };
        let row = |label: &str, value: String| {
            div()
                .flex()
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(p.muted)
                        .child(label.to_string()),
                )
                .child(div().min_w_0().overflow_hidden().child(value))
        };
        let local = self.server_is_local;
        div()
            .max_w(px(820.))
            .flex()
            .flex_col()
            .gap_3()
            .child(row(
                "Address",
                self.server_url.clone().unwrap_or_else(|| "none".into()),
            ))
            .child(row(
                "Runs",
                if local {
                    "On this computer".into()
                } else {
                    "On another computer".into()
                },
            ))
            .child(row("Status", status))
            .child(row(
                "Log file",
                config::config_file("server.log").display().to_string(),
            ))
            .child(
                div()
                    .flex()
                    .gap_1p5()
                    .when(local, |el| {
                        el.child(
                            button("settings-restart", "Restart server".into(), p).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.restart_server(window, cx)
                                }),
                            ),
                        )
                    })
                    .child(
                        button("settings-log-refresh", "Reload log".into(), p).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.server_log = read_server_log();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button(
                            "settings-disconnect",
                            "Connect to another server…".into(),
                            p,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| {
                                this.settings = None;
                                this.disconnect(&Disconnect, window, cx)
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Server log"),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .text_xs()
                    .text_color(p.muted)
                    .when_some(code_font, |el, font| el.font_family(font))
                    .child(if self.server_log.trim().is_empty() {
                        if local {
                            "The log is empty.".to_string()
                        } else {
                            "This app did not start the server, so its log is on that computer."
                                .to_string()
                        }
                    } else {
                        self.server_log.clone()
                    }),
            )
            .into_any_element()
    }

    fn render_keymap_page(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = div().flex().flex_col();
        for command in COMMANDS {
            let keys = keys_for(window, command.action().as_ref());
            rows = rows.child(
                div()
                    .py_1()
                    .flex()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().flex_1().child(command.title))
                    .child(
                        div()
                            .w(px(150.))
                            .text_color(p.muted)
                            .child(format!("/{}", command.name)),
                    )
                    .child(
                        div()
                            .w(px(170.))
                            .text_color(if keys.is_empty() { p.muted } else { p.text })
                            .child(if keys.is_empty() {
                                "unbound".into()
                            } else {
                                keys
                            }),
                    ),
            );
        }
        div()
            .max_w(px(820.))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().text_sm().text_color(p.muted).child(
                    "Keys come from keymap.json, in the shape Zed uses. Edit it, then reload.",
                ),
            )
            .child(self.render_file_buttons("keymap.json", p, cx))
            .child(rows)
            .into_any_element()
    }

    fn render_appearance_page(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.global::<Theme>();
        let mode = match theme.mode {
            theme::Mode::Auto => "Follows the system",
            theme::Mode::Light => "Light",
            theme::Mode::Dark => "Dark",
        };
        let font = |f: &Option<String>| f.clone().unwrap_or_else(|| "System default".into());
        let values = [
            ("Mode", mode.to_string()),
            ("Interface font", font(&theme.ui_font)),
            ("Message font", font(&theme.message_font)),
            ("Code font", font(&theme.code_font)),
            ("Font size", format!("{}", theme.font_size)),
        ];
        let error = theme.load_error.clone();
        let mut rows = div().flex().flex_col();
        for (label, value) in values {
            rows = rows.child(
                div()
                    .py_1()
                    .flex()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().w(px(160.)).text_color(p.muted).child(label))
                    .child(value),
            );
        }
        div()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Colors and fonts come from theme.json. Edit it, then reload."),
            )
            .when_some(error, |el, error| {
                el.child(div().text_sm().text_color(p.danger).child(error))
            })
            .child(self.render_file_buttons("theme.json", p, cx))
            .child(rows)
            .into_any_element()
    }

    fn render_file_buttons(
        &self,
        name: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .gap_1p5()
            .child(button("settings-edit", format!("Edit {name}"), p).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.open_config(name, cx)),
            ))
            .child(
                button("settings-reload", "Reload".into(), p).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.reload_config(&ReloadConfig, window, cx)
                    },
                )),
            )
            .into_any_element()
    }
}
