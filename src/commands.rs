//! Every command the user can run, listed once.
//!
//! A command pairs a name and a title with the key action that runs it. The shortcut list
//! reads this list, and the slash menu and command palette will read it too, so a new
//! command shows up everywhere by being added here (and, for a default key, in `keymap.rs`).

use gpui::Action;

use crate::keymap::*;

pub struct Command {
    /// The name typed after `/` in the composer, in lowercase words joined by `-`.
    #[allow(dead_code)] // Read by the slash menu once it lands.
    pub name: &'static str,
    /// What the command does, as lists show it.
    pub title: &'static str,
    action: fn() -> Box<dyn Action>,
}

impl Command {
    /// The action to dispatch to run the command; its key binding is the command's shortcut.
    pub fn action(&self) -> Box<dyn Action> {
        (self.action)()
    }
}

fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

/// All commands, in the order lists show them.
pub static COMMANDS: &[Command] = &[
    Command {
        name: "new",
        title: "New thread",
        action: boxed::<NewThread>,
    },
    Command {
        name: "add-project",
        title: "Add project",
        action: boxed::<AddProject>,
    },
    Command {
        name: "rename",
        title: "Rename thread",
        action: boxed::<RenameThread>,
    },
    Command {
        name: "model",
        title: "Switch model for new threads",
        action: boxed::<CycleModel>,
    },
    Command {
        name: "worktree",
        title: "New thread in a worktree / the project folder",
        action: boxed::<ToggleWorktree>,
    },
    Command {
        name: "next",
        title: "Next thread",
        action: boxed::<NextThread>,
    },
    Command {
        name: "previous",
        title: "Previous thread",
        action: boxed::<PreviousThread>,
    },
    Command {
        name: "focus",
        title: "Focus message box",
        action: boxed::<FocusComposer>,
    },
    Command {
        name: "attach",
        title: "Attach files",
        action: boxed::<AttachFiles>,
    },
    Command {
        name: "sidebar",
        title: "Toggle sidebar",
        action: boxed::<ToggleSidebar>,
    },
    Command {
        name: "changes",
        title: "Show changes",
        action: boxed::<ToggleDiff>,
    },
    Command {
        name: "changes-scope",
        title: "Changes: this turn / all turns",
        action: boxed::<ToggleDiffScope>,
    },
    Command {
        name: "terminal",
        title: "Show terminal",
        action: boxed::<ToggleTerminal>,
    },
    Command {
        name: "clear-terminal",
        title: "Clear terminal",
        action: boxed::<ClearTerminal>,
    },
    Command {
        name: "stop",
        title: "Stop turn",
        action: boxed::<StopThread>,
    },
    Command {
        name: "archive",
        title: "Archive thread",
        action: boxed::<ArchiveThread>,
    },
    Command {
        name: "settle",
        title: "Settle / unsettle thread",
        action: boxed::<ToggleSettled>,
    },
    Command {
        name: "section",
        title: "Move thread to section",
        action: boxed::<MoveToSection>,
    },
    Command {
        name: "fold-section",
        title: "Fold / unfold section",
        action: boxed::<ToggleSection>,
    },
    Command {
        name: "settled",
        title: "Show / hide settled threads",
        action: boxed::<ToggleSettledSection>,
    },
    Command {
        name: "pr",
        title: "Open pull request",
        action: boxed::<OpenPullRequest>,
    },
    Command {
        name: "help",
        title: "Show shortcuts",
        action: boxed::<ToggleShortcuts>,
    },
    Command {
        name: "reload-config",
        title: "Reload config",
        action: boxed::<ReloadConfig>,
    },
    Command {
        name: "config-folder",
        title: "Open config folder",
        action: boxed::<OpenConfigFolder>,
    },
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
