//! The slash menu: typing `/` at the start of the composer lists the commands that can run
//! now; `/name` narrows the list, and a command that takes an argument lists its choices
//! after a space (`/section Bugs`, `/model opus`).

use super::*;
use crate::commands::{self, COMMANDS, Command, Needs};

/// One row of the slash menu.
pub(super) struct SlashItem {
    pub(super) label: String,
    pub(super) detail: String,
    /// The command whose shortcut the row shows.
    pub(super) command: &'static Command,
    /// For an argument row, the argument it stands for.
    pub(super) arg: Option<String>,
}

/// What the composer holds when it is a slash command: the name typed so far and, after a
/// space, the argument.
fn parse(text: &str) -> Option<(&str, Option<&str>)> {
    let rest = text.strip_prefix('/')?;
    if rest.contains('\n') {
        return None;
    }
    Some(match rest.split_once(' ') {
        Some((name, arg)) => (name, Some(arg.trim_start())),
        None => (rest, None),
    })
}

/// Commands matching a typed name: names that start with it first, then names that contain it.
fn matching<'a>(
    typed: &str,
    commands: impl Iterator<Item = &'a Command> + Clone,
) -> Vec<&'a Command> {
    let typed = typed.to_lowercase();
    let mut out: Vec<&Command> = commands
        .clone()
        .filter(|c| c.name.starts_with(&typed))
        .collect();
    out.extend(commands.filter(|c| !c.name.starts_with(&typed) && c.name.contains(&typed)));
    out
}

impl Workspace {
    pub(super) fn command_available(&self, command: &Command) -> bool {
        match command.needs {
            Needs::Nothing => true,
            Needs::Thread => self.current_thread().is_some(),
            Needs::Running => self.current_thread().is_some_and(|t| t.is_working()),
            Needs::NewThread => self.current_thread().is_none(),
            Needs::Approval => self.waiting_approval().is_some(),
            Needs::OtherWaiting => self.next_waiting_thread().is_some(),
            Needs::Review => self.diff.is_some(),
        }
    }

    /// The rows of the slash menu for what the composer holds, or `None` when the menu is
    /// closed.
    pub(super) fn slash_items(&self, cx: &App) -> Option<Vec<SlashItem>> {
        let text = self.composer.read(cx).text();
        let (name, arg) = parse(text)?;
        let available = COMMANDS.iter().filter(|c| self.command_available(c));
        let Some(arg) = arg else {
            let items: Vec<SlashItem> = matching(name, available)
                .into_iter()
                .map(|command| SlashItem {
                    label: match command.args {
                        Some(args) => format!("/{} {args}", command.name),
                        None => format!("/{}", command.name),
                    },
                    detail: command.title.to_string(),
                    command,
                    arg: None,
                })
                .collect();
            return (!items.is_empty()).then_some(items);
        };
        let command = commands::find(name).filter(|c| self.command_available(c))?;
        command.args?;
        let typed = arg.trim().to_lowercase();
        let choices = self.slash_choices(command, cx);
        let exact = choices
            .iter()
            .any(|(value, _)| value.to_lowercase() == typed);
        let mut items: Vec<SlashItem> = choices
            .into_iter()
            .filter(|(value, _)| value.to_lowercase().contains(&typed))
            .map(|(value, detail)| SlashItem {
                label: value.clone(),
                detail,
                command,
                arg: Some(value),
            })
            .collect();
        // Sections and titles are free text: offer what was typed as it is.
        if matches!(command.name, "section" | "rename") && !typed.is_empty() && !exact {
            let value = arg.trim().to_string();
            items.insert(
                0,
                SlashItem {
                    label: value.clone(),
                    detail: if command.name == "section" {
                        "new section".into()
                    } else {
                        "new title".into()
                    },
                    command,
                    arg: Some(value),
                },
            );
        }
        Some(items)
    }

    /// The values a command's argument can take, with a note for each.
    fn slash_choices(&self, command: &Command, cx: &App) -> Vec<(String, String)> {
        match command.name {
            "model" => protocol::MODEL_CHOICES
                .iter()
                .filter(|(instance, _, _)| {
                    self.provider_usable(instance)
                        && self.thread_instance().is_none_or(|keep| keep == *instance)
                })
                .map(|(instance, _, label)| {
                    (
                        label.to_string(),
                        protocol::provider_label(instance).to_string(),
                    )
                })
                .collect(),
            "section" => {
                let current = self.current_thread().and_then(|t| t.section.clone());
                self.section_suggestions(cx)
                    .into_iter()
                    .map(|name| {
                        let note = if current.as_deref() == Some(name.as_str()) {
                            "current section"
                        } else {
                            "section"
                        };
                        (name, note.to_string())
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn slash_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(items) = self.slash_items(cx) else {
            return;
        };
        if items.is_empty() {
            return;
        }
        let len = items.len() as isize;
        self.slash_index = ((self.slash_index as isize + delta).rem_euclid(len)) as usize;
        cx.notify();
    }

    /// Tab: fill in the selected row, as `/name ` or `/name value`.
    pub(super) fn slash_complete(&mut self, cx: &mut Context<Self>) {
        let Some(items) = self.slash_items(cx) else {
            return;
        };
        let Some(item) = items.get(self.slash_index.min(items.len().saturating_sub(1))) else {
            return;
        };
        let text = match &item.arg {
            Some(arg) => format!("/{} {arg}", item.command.name),
            None if item.command.args.is_some() => format!("/{} ", item.command.name),
            None => format!("/{}", item.command.name),
        };
        self.composer
            .update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Enter while the composer holds a slash command. Returns false when the text is not a
    /// command after all, so it goes to the agent as a message.
    pub(super) fn slash_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.composer.read(cx).text().to_string();
        let Some((name, arg)) = parse(&text) else {
            return false;
        };
        let items = self.slash_items(cx).unwrap_or_default();
        let picked = items.get(self.slash_index.min(items.len().saturating_sub(1)));
        match arg {
            None => {
                let Some(item) = picked else { return false };
                let command = item.command;
                if command.args.is_some() && command.name != name {
                    // Picked from the list: fill it in and wait for the argument.
                    self.slash_complete(cx);
                    return true;
                }
                self.clear_composer(cx);
                self.run_command(command, None, window, cx);
            }
            Some(typed) => {
                let Some(command) = commands::find(name).filter(|c| self.command_available(c))
                else {
                    return false;
                };
                let value = picked
                    .and_then(|item| item.arg.clone())
                    .unwrap_or_else(|| typed.trim().to_string());
                self.clear_composer(cx);
                self.run_command(command, Some(value), window, cx);
            }
        }
        true
    }

    fn clear_composer(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |input, cx| input.set_text("", cx));
        self.slash_index = 0;
    }

    /// Runs a command, with the argument typed after its name if it takes one.
    pub(super) fn run_command(
        &mut self,
        command: &Command,
        arg: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arg = arg.filter(|a| !a.is_empty());
        match (command.name, arg) {
            ("model", Some(arg)) => {
                let wanted = arg.to_lowercase();
                let found = protocol::MODEL_CHOICES
                    .iter()
                    .find(|(instance, model, label)| {
                        self.provider_usable(instance)
                            && self.thread_instance().is_none_or(|keep| keep == *instance)
                            && (label.to_lowercase().contains(&wanted)
                                || model.to_lowercase().contains(&wanted))
                    });
                match found {
                    Some((instance, model, _)) => {
                        self.choose_model(protocol::model_selection(instance, model), cx)
                    }
                    None => {
                        self.notice = Some(format!("No model matches \"{arg}\"."));
                        cx.notify();
                    }
                }
            }
            ("section", Some(arg)) => {
                self.section_input
                    .update(cx, |input, cx| input.set_text(arg, cx));
                self.commit_section(window, cx);
            }
            ("rename", Some(arg)) => {
                self.rename_input
                    .update(cx, |input, cx| input.set_text(arg, cx));
                self.commit_rename(window, cx);
            }
            _ => window.dispatch_action(command.action(), cx),
        }
    }

    pub(super) fn render_slash_menu(
        &self,
        items: &[SlashItem],
        p: Palette,
        window: &Window,
    ) -> AnyElement {
        let selected = self.slash_index.min(items.len().saturating_sub(1));
        let mut menu = div().flex().flex_col().gap_0p5().text_sm().child(
            div()
                .flex()
                .justify_between()
                .px_2()
                .text_xs()
                .text_color(p.muted)
                .child("Commands")
                .child("↑↓ choose · Enter runs · Tab completes · Esc clears"),
        );
        if items.is_empty() {
            menu = menu.child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(p.muted)
                    .child("No matches. Type a new name and press Enter."),
            );
        }
        for (i, item) in items.iter().take(8).enumerate() {
            let keys = if item.arg.is_none() {
                keys_for(window, item.command.action().as_ref())
            } else {
                String::new()
            };
            menu = menu.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .flex()
                    .gap_3()
                    .when(i == selected, |el| el.bg(p.row_selected))
                    .child(
                        div()
                            .w(px(180.))
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(p.muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(item.detail.clone()),
                    )
                    .child(div().text_xs().text_color(p.muted).child(keys)),
            );
        }
        menu.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_names_and_arguments() {
        assert_eq!(parse("/"), Some(("", None)));
        assert_eq!(parse("/sec"), Some(("sec", None)));
        assert_eq!(
            parse("/section Bugs fix"),
            Some(("section", Some("Bugs fix")))
        );
        assert_eq!(parse("/section "), Some(("section", Some(""))));
        assert_eq!(parse("hello /x"), None);
        assert_eq!(parse("/x\nmore"), None);
    }

    #[test]
    fn prefix_matches_come_first() {
        let names: Vec<_> = matching("se", COMMANDS.iter())
            .iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(&names[..2], &["section", "settle"]);
        assert!(names.contains(&"changes-scope") || names.contains(&"settled"));
        assert!(matching("zzz", COMMANDS.iter()).is_empty());
    }
}
