//! What the agent did between messages: commands it ran, files it changed or read, and
//! other tools, read from the thread's turn items. The timeline shows a run of them as one
//! line that opens into the list.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum ActivityKind {
    Command {
        command: String,
        output: Option<String>,
        exit_code: Option<i64>,
    },
    /// Files written; each is (operation, path).
    FileChange {
        files: Vec<(String, String)>,
    },
    /// Files read or searched (Claude Code's Read, Grep, Glob and LS).
    Read {
        what: String,
    },
    WebSearch {
        query: String,
    },
    /// Any other tool, by name.
    Tool {
        name: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub id: String,
    pub kind: ActivityKind,
    /// `running`, `completed`, `failed` or `cancelled`.
    pub status: String,
    pub started_at: String,
    pub completed_at: Option<String>,
    /// The provider's own id for the item, which an approval request for it shares.
    pub native_ref: Value,
}

impl Activity {
    pub fn is_running(&self) -> bool {
        self.status == "running"
    }

    pub fn failed(&self) -> bool {
        match &self.kind {
            ActivityKind::Command { exit_code, .. } => {
                self.status == "failed" || exit_code.is_some_and(|c| c != 0)
            }
            _ => self.status == "failed",
        }
    }
}

fn text(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The last part of a path, which is what a summary line has room for.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// Reads a turn item if it is something the agent did.
pub fn activity_from_item(item: &Value) -> Option<Activity> {
    // Preparing the workspace is the server's step, not the agent's; a failure shows as
    // the run's error.
    if item.get("id")?.as_str()?.contains("workspace-preparation") {
        return None;
    }
    let kind = match item.get("type")?.as_str()? {
        "command_execution" => ActivityKind::Command {
            command: text(item, "input"),
            output: item
                .get("output")
                .and_then(Value::as_str)
                .map(str::to_string),
            exit_code: item.get("exitCode").and_then(Value::as_i64),
        },
        "file_change" => {
            let mut files: Vec<(String, String)> = item
                .get("changes")
                .and_then(Value::as_array)
                .map(|changes| {
                    changes
                        .iter()
                        .map(|c| (text(c, "operation"), text(c, "path")))
                        .filter(|(_, path)| !path.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            if files.is_empty() {
                let name = text(item, "fileName");
                if !name.is_empty() {
                    files.push(("update".into(), name));
                }
            }
            ActivityKind::FileChange { files }
        }
        "web_search" => ActivityKind::WebSearch {
            query: item
                .get("patterns")
                .and_then(Value::as_array)
                .and_then(|p| p.first())
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        },
        "dynamic_tool" | "mcp_tool_call" => {
            let name = text(item, "toolName");
            let input = item.get("input");
            let field = |keys: &[&str]| -> String {
                keys.iter()
                    .find_map(|k| input?.get(*k)?.as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            match name.to_lowercase().as_str() {
                "read" => ActivityKind::Read {
                    what: field(&["file_path", "path"]),
                },
                "grep" | "glob" => ActivityKind::Read {
                    what: field(&["pattern"]),
                },
                "ls" => ActivityKind::Read {
                    what: field(&["path"]),
                },
                _ => ActivityKind::Tool {
                    detail: field(&["description", "subject", "prompt", "query", "url"]),
                    name: if name.is_empty() {
                        "a tool".into()
                    } else {
                        name
                    },
                },
            }
        }
        _ => return None,
    };
    Some(Activity {
        id: item.get("id")?.as_str()?.to_string(),
        kind,
        status: text(item, "status"),
        started_at: item
            .get("startedAt")
            .or_else(|| item.get("updatedAt"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        completed_at: item
            .get("completedAt")
            .and_then(Value::as_str)
            .map(str::to_string),
        native_ref: item.get("nativeItemRef").cloned().unwrap_or(Value::Null),
    })
}

/// Reads a `turn-item.updated` event if its item is something the agent did.
pub fn activity_from_event(event: &Value) -> Option<Activity> {
    if event.get("type")?.as_str()? != "turn-item.updated" {
        return None;
    }
    activity_from_item(event.get("payload")?)
}

/// Names up to three items and counts the rest: "a.rs, b.rs and 2 more".
fn list(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1..=3 => {
            let mut s = names[..names.len() - 1].join(", ");
            if names.len() > 1 {
                s.push_str(" and ");
            }
            s.push_str(&names[names.len() - 1]);
            s
        }
        n => format!("{} and {} more", names[..2].join(", "), n - 2),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The one-line summary of a run of activities: "Ran `cargo test`, edited a.rs and b.rs".
pub fn summarize(group: &[&Activity]) -> String {
    let mut commands: Vec<&str> = Vec::new();
    let mut edited: Vec<String> = Vec::new();
    let mut reads = 0;
    let mut searches = 0;
    let mut tools: Vec<String> = Vec::new();
    for activity in group {
        match &activity.kind {
            ActivityKind::Command { command, .. } => commands.push(command),
            ActivityKind::FileChange { files } => {
                for (_, path) in files {
                    let name = file_name(path).to_string();
                    if !edited.contains(&name) {
                        edited.push(name);
                    }
                }
            }
            ActivityKind::Read { .. } => reads += 1,
            ActivityKind::WebSearch { .. } => searches += 1,
            ActivityKind::Tool { name, .. } => {
                if !tools.contains(name) {
                    tools.push(name.clone());
                }
            }
        }
    }
    let mut parts = Vec::new();
    match commands.as_slice() {
        [] => {}
        [one] => {
            let line = one.lines().next().unwrap_or_default();
            let short: String = line.chars().take(48).collect();
            let more = if short.len() < one.len() { "…" } else { "" };
            parts.push(format!("ran {short}{more}"));
        }
        many => parts.push(format!("ran {} commands", many.len())),
    }
    if !edited.is_empty() {
        parts.push(format!("edited {}", list(&edited)));
    }
    if reads > 0 {
        parts.push(format!("read {}", plural(reads, "file", "files")));
    }
    if searches > 0 {
        parts.push(format!(
            "searched the web {}",
            if searches == 1 {
                "once".to_string()
            } else {
                format!("{searches} times")
            }
        ));
    }
    if !tools.is_empty() {
        parts.push(format!("used {}", list(&tools)));
    }
    let mut line = parts.join(", ");
    if let Some(first) = line.get(..1) {
        line = first.to_uppercase() + &line[1..];
    }
    line
}

/// Seconds since the Unix epoch of a server time (`2026-12-01T10:00:00.000Z`).
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.split(':');
    let (h, min) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
    );
    let sec: f64 = t.next()?.parse().ok()?;
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + h * 3600 + min * 60) as f64 + sec)
}

pub fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

/// A duration as the timeline shows it: "8s", "2:14", "1:02:03".
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else if m > 0 {
        format!("{m}:{s:02}")
    } else {
        format!("{s}s")
    }
}

/// How long a run of activities took, from the first start to the last end.
pub fn group_duration(group: &[&Activity]) -> Option<f64> {
    let start = group
        .iter()
        .filter_map(|a| parse_time(&a.started_at))
        .fold(f64::INFINITY, f64::min);
    let end = group
        .iter()
        .filter_map(|a| a.completed_at.as_deref().and_then(parse_time))
        .fold(f64::NEG_INFINITY, f64::max);
    (start.is_finite() && end.is_finite() && end >= start).then_some(end - start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_items() {
        let command = activity_from_item(&json!({
            "id": "i1", "type": "command_execution", "status": "completed", "input": "cargo test",
            "exitCode": 1, "output": "failed", "startedAt": "2026-12-01T10:00:00.000Z",
            "completedAt": "2026-12-01T10:00:08.000Z", "nativeItemRef": {"id": "x"},
        }))
        .unwrap();
        assert!(command.failed());
        let edit = activity_from_item(&json!({
            "id": "i2", "type": "file_change", "status": "completed",
            "changes": [{"operation": "update", "path": "src/a.rs"}, {"operation": "add", "path": "src/b.rs"}],
        }))
        .unwrap();
        let read = activity_from_item(&json!({
            "id": "i3", "type": "dynamic_tool", "status": "completed", "toolName": "Read",
            "input": {"file_path": "/x/README.md"},
        }))
        .unwrap();
        assert_eq!(
            read.kind,
            ActivityKind::Read {
                what: "/x/README.md".into()
            }
        );
        assert!(activity_from_item(&json!({"id": "m", "type": "assistant_message"})).is_none());
        assert_eq!(
            summarize(&[&command, &edit, &read]),
            "Ran cargo test, edited a.rs and b.rs, read 1 file"
        );
        assert_eq!(group_duration(&[&command]), Some(8.0));
    }

    #[test]
    fn lists_and_times() {
        let names: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(list(&names), "a, b and 2 more");
        assert_eq!(list(&names[..3]), "a, b and c");
        assert_eq!(parse_time("1970-01-02T00:00:01.500Z"), Some(86401.5));
        assert_eq!(format_duration(134.0), "2:14");
        assert_eq!(format_duration(8.2), "8s");
    }
}
