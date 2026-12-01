//! Quick open and the command palette (S4). Cmd-K finds a thread by title, project or
//! section, with the threads that need the user and the running ones first. Typing `>`
//! turns the same box into the command palette, which lists `crate::commands::COMMANDS`.

use super::*;
use crate::activity;
use crate::commands::{COMMANDS, Command};
use gpui::relative;

pub(super) struct PaletteState {
    pub(super) input: Entity<TextInput>,
    pub(super) index: usize,
    _subscription: Subscription,
}

/// One row of the palette.
pub(super) enum PaletteItem {
    Thread { id: String, group: &'static str },
    Command(&'static Command),
}

/// "3m", "5h", "2d": how long ago a server time was.
fn age(time: &str) -> String {
    let Some(at) = activity::parse_time(time) else {
        return String::new();
    };
    let s = (activity::now_seconds() - at).max(0.0);
    if s < 60.0 {
        "now".into()
    } else if s < 3600.0 {
        format!("{}m", (s / 60.0) as u64)
    } else if s < 86400.0 {
        format!("{}h", (s / 3600.0) as u64)
    } else {
        format!("{}d", (s / 86400.0) as u64)
    }
}

/// Every word of the query appears somewhere in the haystack.
fn matches(query: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

impl Workspace {
    pub(super) fn open_palette(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new("Find a thread, or > for commands", cx));
        input.update(cx, |input, cx| input.set_text(text.to_string(), cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit => this.palette_submit(window, cx),
                InputEvent::Cancel => this.close_palette(window, cx),
                InputEvent::Up => this.palette_move(-1, cx),
                InputEvent::Down => this.palette_move(1, cx),
                InputEvent::Changed => {
                    if let Some(palette) = &mut this.palette {
                        palette.index = 0;
                    }
                    cx.notify();
                }
                InputEvent::Complete => {}
            },
        );
        window.focus(&input.focus_handle(cx));
        self.palette = Some(PaletteState {
            input,
            index: 0,
            _subscription: subscription,
        });
        self.shortcuts_visible = false;
        cx.notify();
    }

    pub(super) fn quick_open(
        &mut self,
        _: &QuickOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
        } else {
            self.open_palette("", window, cx);
        }
    }

    pub(super) fn command_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(">", window, cx);
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.composer.focus_handle(cx));
        cx.notify();
    }

    /// The palette's rows for what is typed.
    pub(super) fn palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let Some(palette) = &self.palette else {
            return Vec::new();
        };
        let text = palette.input.read(cx).text().to_string();
        let commands = |query: &str| -> Vec<PaletteItem> {
            COMMANDS
                .iter()
                .filter(|c| self.command_available(c))
                .filter(|c| matches(query, &format!("{} {}", c.name, c.title)))
                .map(PaletteItem::Command)
                .collect()
        };
        if let Some(query) = text.strip_prefix('>') {
            return commands(query.trim());
        }
        let query = text.trim();
        let project_title = |id: &str| {
            self.projects
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.title.clone())
                .unwrap_or_default()
        };
        let mut threads: Vec<&ThreadShell> = self
            .threads
            .values()
            .filter(|t| t.is_listed())
            .filter(|t| {
                query.is_empty()
                    || matches(
                        query,
                        &format!(
                            "{} {} {}",
                            t.title,
                            project_title(&t.project_id),
                            t.section.clone().unwrap_or_default()
                        ),
                    )
            })
            .collect();
        threads.sort_by(|a, b| b.sort_key().cmp(a.sort_key()));
        let mut items = Vec::new();
        for (group, pick) in [
            ("Needs you", ThreadState::NeedsYou),
            ("Running", ThreadState::Running),
        ] {
            items.extend(threads.iter().filter(|t| t.state(None) == pick).map(|t| {
                PaletteItem::Thread {
                    id: t.id.clone(),
                    group,
                }
            }));
        }
        items.extend(
            threads
                .iter()
                .filter(|t| !matches!(t.state(None), ThreadState::NeedsYou | ThreadState::Running))
                .map(|t| PaletteItem::Thread {
                    id: t.id.clone(),
                    group: "Threads",
                }),
        );
        if !query.is_empty() {
            items.extend(commands(query).into_iter().take(4));
        }
        items
    }

    fn palette_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.palette_items(cx).len().min(PALETTE_ROWS) as isize;
        if let Some(palette) = &mut self.palette
            && len > 0
        {
            palette.index = ((palette.index as isize + delta).rem_euclid(len)) as usize;
            cx.notify();
        }
    }

    fn palette_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.palette.as_ref().map_or(0, |p| p.index);
        let items = self.palette_items(cx);
        let Some(item) = items.get(index.min(items.len().saturating_sub(1))) else {
            return;
        };
        match item {
            PaletteItem::Thread { id, .. } => {
                let id = id.clone();
                self.palette = None;
                self.select_thread(Some(id), window, cx);
            }
            PaletteItem::Command(command) => {
                let command = *command;
                self.close_palette(window, cx);
                if command.name == "model" {
                    // Choosing from the list beats cycling through it.
                    self.composer_menu = Some(ComposerMenu::Model);
                    cx.notify();
                } else {
                    self.run_command(command, None, window, cx);
                }
            }
        }
    }

    pub(super) fn render_palette(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let items = self.palette_items(cx);
        let selected = palette.index.min(items.len().saturating_sub(1));
        let mut list = div().flex().flex_col().py_1();
        let mut last_group = "";
        for (i, item) in items.iter().take(PALETTE_ROWS).enumerate() {
            let group = match item {
                PaletteItem::Thread { group, .. } => *group,
                PaletteItem::Command(_) => "Commands",
            };
            if group != last_group {
                last_group = group;
                list = list.child(
                    div()
                        .px_4()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(group),
                );
            }
            let row = div()
                .id(SharedString::from(format!("palette-{i}")))
                .mx_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .when(i == selected, |el| el.bg(p.row_selected))
                .when(i != selected, |el| el.hover(|s| s.bg(p.row_hover)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if let Some(palette) = &mut this.palette {
                        palette.index = i;
                    }
                    this.palette_submit(window, cx);
                }));
            let row = match item {
                PaletteItem::Thread { id, .. } => {
                    let Some(thread) = self.threads.get(id) else {
                        continue;
                    };
                    let project = self
                        .projects
                        .iter()
                        .find(|p| p.id == thread.project_id)
                        .map(|p| p.title.clone())
                        .unwrap_or_default();
                    let state = thread.state(self.seen_runs.get(id).map(String::as_str));
                    let note = match state {
                        ThreadState::NeedsYou => "waiting for you".to_string(),
                        ThreadState::Running => "running".to_string(),
                        _ if thread.is_settled() => "Settled".to_string(),
                        _ => age(thread.sort_key()),
                    };
                    row.child(sidebar::status_icon(state, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if thread.title.is_empty() {
                                    "Untitled".to_string()
                                } else {
                                    thread.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(format!("{project} · {note}")),
                        )
                }
                PaletteItem::Command(command) => {
                    let keys = keys_for(window, command.action().as_ref());
                    row.child(div().w(px(8.)))
                        .child(div().flex_1().min_w_0().child(command.title))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(format!("/{}", command.name)),
                        )
                        .when(!keys.is_empty(), |el| {
                            el.child(div().text_xs().text_color(p.muted).child(keys))
                        })
                }
            };
            list = list.child(row);
        }
        if items.is_empty() {
            list = list.child(
                div()
                    .px_4()
                    .py_3()
                    .text_color(p.muted)
                    .child("Nothing matches."),
            );
        }
        let panel = div()
            .id("palette")
            .w(px(600.))
            .max_w(relative(0.9))
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow_lg()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Clicks inside the panel stay in it.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(p.border)
                    .child(palette.input.clone()),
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
                    .child("↑↓ choose · Enter opens · > commands only · Esc closes"),
            );
        Some(
            div()
                .id("palette-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(80.))
                .bg(gpui::black().opacity(0.15))
                .on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.close_palette(window, cx)),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

/// The most rows the palette shows.
const PALETTE_ROWS: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_every_word() {
        assert!(matches("rate api", "Add rate limit headers api-server"));
        assert!(!matches("rate web", "Add rate limit headers api-server"));
        assert!(matches("", "anything"));
    }
}
