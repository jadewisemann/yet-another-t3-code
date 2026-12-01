//! Every command the user can run, listed once.
//!
//! A command pairs a name and a title with the key action that runs it. The shortcut list
//! and the composer's slash menu read this list (the command palette will too), so a new
//! command shows up everywhere by being added here (and, for a default key, in `keymap.rs`).

use gpui::Action;

use crate::keymap::*;

pub struct Command {
    /// The name typed after `/` in the composer, in lowercase words joined by `-`.
    pub name: &'static str,
    /// What the command does, as lists show it.
    pub title: &'static str,
    /// What the command takes after its name, as the slash menu shows it (`<section>`).
    /// Commands without it run as soon as they are picked.
    pub args: Option<&'static str>,
    /// When the command can run; the slash menu hides it otherwise.
    pub needs: Needs,
    action: fn() -> Box<dyn Action>,
}

/// What has to be true for a command to make sense.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Needs {
    Nothing,
    /// A thread is open.
    Thread,
    /// The open thread is running a turn.
    Running,
    /// No thread is open: the composer starts a new one.
    NewThread,
    /// The open thread waits for an approval.
    Approval,
    /// Another thread waits for the user.
    OtherWaiting,
    /// The review panel is open.
    Review,
}

impl Command {
    /// The action to dispatch to run the command; its key binding is the command's shortcut.
    pub fn action(&self) -> Box<dyn Action> {
        (self.action)()
    }

    const fn new(name: &'static str, title: &'static str, action: fn() -> Box<dyn Action>) -> Self {
        Command {
            name,
            title,
            args: None,
            needs: Needs::Nothing,
            action,
        }
    }

    const fn args(mut self, args: &'static str) -> Self {
        self.args = Some(args);
        self
    }

    const fn needs(mut self, needs: Needs) -> Self {
        self.needs = needs;
        self
    }
}

/// The command called `name`, if any.
pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

/// All commands, in the order lists show them: the ones used while writing first.
pub static COMMANDS: &[Command] = &[
    Command::new("new", "New thread", boxed::<NewThread>),
    Command::new("open", "Find a thread", boxed::<QuickOpen>),
    Command::new("commands", "Find a command", boxed::<CommandPalette>),
    Command::new("model", "Model for the next message", boxed::<CycleModel>).args("<model>"),
    Command::new(
        "worktree",
        "New thread in a worktree / the project folder",
        boxed::<ToggleWorktree>,
    )
    .needs(Needs::NewThread),
    Command::new("attach", "Attach files", boxed::<AttachFiles>),
    Command::new("rename", "Rename thread", boxed::<RenameThread>)
        .args("<title>")
        .needs(Needs::Thread),
    Command::new("section", "Move thread to section", boxed::<MoveToSection>)
        .args("<section>")
        .needs(Needs::Thread),
    Command::new("settle", "Settle / unsettle thread", boxed::<ToggleSettled>).needs(Needs::Thread),
    Command::new("stop", "Stop turn", boxed::<StopThread>).needs(Needs::Running),
    Command::new("approve", "Approve the request", boxed::<ApproveRequest>).needs(Needs::Approval),
    Command::new(
        "approve-session",
        "Approve, and allow the same for this session",
        boxed::<ApproveForSession>,
    )
    .needs(Needs::Approval),
    Command::new("deny", "Deny the request", boxed::<DeclineRequest>).needs(Needs::Approval),
    Command::new(
        "waiting",
        "Go to the thread that needs you",
        boxed::<NextWaiting>,
    )
    .needs(Needs::OtherWaiting),
    Command::new("archive", "Archive thread", boxed::<ArchiveThread>).needs(Needs::Thread),
    Command::new("changes", "Show changes", boxed::<ToggleDiff>).needs(Needs::Thread),
    Command::new(
        "changes-scope",
        "Changes: this turn / all turns",
        boxed::<ToggleDiffScope>,
    )
    .needs(Needs::Thread),
    Command::new("next-file", "Next file in the review", boxed::<NextFile>).needs(Needs::Review),
    Command::new(
        "previous-file",
        "Previous file in the review",
        boxed::<PreviousFile>,
    )
    .needs(Needs::Review),
    Command::new("pr", "Open pull request", boxed::<OpenPullRequest>).needs(Needs::Thread),
    Command::new("terminal", "Show terminal", boxed::<ToggleTerminal>),
    Command::new("clear-terminal", "Clear terminal", boxed::<ClearTerminal>),
    Command::new("add-project", "Add project", boxed::<AddProject>),
    Command::new("next", "Next thread", boxed::<NextThread>),
    Command::new("previous", "Previous thread", boxed::<PreviousThread>),
    Command::new("focus", "Focus message box", boxed::<FocusComposer>),
    Command::new("sidebar", "Toggle sidebar", boxed::<ToggleSidebar>),
    Command::new(
        "fold-section",
        "Fold / unfold section",
        boxed::<ToggleSection>,
    ),
    Command::new(
        "settled",
        "Show / hide settled threads",
        boxed::<ToggleSettledSection>,
    ),
    Command::new("help", "Show shortcuts", boxed::<ToggleShortcuts>),
    Command::new("reload-config", "Reload config", boxed::<ReloadConfig>),
    Command::new("settings", "Settings", boxed::<OpenSettings>),
    Command::new(
        "config-folder",
        "Open config folder",
        boxed::<OpenConfigFolder>,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_are_unique_slash_words() {
        let mut seen = HashSet::new();
        for command in COMMANDS {
            assert!(
                seen.insert(command.name),
                "duplicate command {}",
                command.name
            );
            assert!(
                command
                    .name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-'),
                "{} is not lowercase words joined by -",
                command.name
            );
        }
    }

    #[test]
    fn actions_are_distinct() {
        let mut seen = HashSet::new();
        for command in COMMANDS {
            assert!(
                seen.insert(command.action().name()),
                "{} reuses an action",
                command.name
            );
        }
    }
}
