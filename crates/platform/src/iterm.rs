//! The Claude Code sessions in iTerm2, through its command line program `it2`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

const IT2: &str = "/Applications/iTerm.app/Contents/Resources/utilities/it2";
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub path: String,
    /// `working`, `waiting`, `done`, `error`, `idle` or `background`.
    pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub status: Option<String>,
    /// The last message of Claude. iTerm cuts a long one.
    #[serde(default)]
    pub detail: Option<String>,
    /// Claude works on a turn.
    #[serde(default)]
    pub turn_open: Option<bool>,
    /// Subagents, shells and monitors that run.
    #[serde(default)]
    pub background_tasks: Option<u32>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    window_id: String,
    #[serde(default)]
    formatted: String,
}

/// The sessions that run Claude Code. None when iTerm does not answer.
pub fn sessions() -> Option<Vec<Session>> {
    let format = "\\(session.status)\t\\(session.path)";
    let json = it2(&["session", "list", "--json", "--format", format])?;
    read_sessions(&json)
}

fn read_sessions(json: &str) -> Option<Vec<Session>> {
    let items: Vec<Item> = serde_json::from_str(json).ok()?;
    let session = |item: Item| {
        let (status, path) = item.formatted.split_once('\t')?;
        (!status.is_empty()).then(|| Session {
            id: item.id,
            name: item.name,
            path: path.into(),
            status: status.into(),
        })
    };
    Some(items.into_iter().filter_map(session).collect())
}

pub fn status(id: &str) -> Option<Status> {
    serde_json::from_str(&it2(&["session", "get-status", "-s", id])?).ok()
}

/// Brings the window and the tab of a session to the front.
pub fn focus(id: &str) {
    it2(&["session", "focus", id]);
    let _ = crate::open::open_app("iTerm");
}

/// Opens a new window and starts Claude Code in this folder.
pub fn start_claude(folder: &str) -> Result<(), String> {
    let answer = it2(&["window", "new"]).ok_or("iTerm did not open a window")?;
    let window = answer
        .split_once("window:")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .ok_or_else(|| format!("iTerm gave no window: {answer}"))?;
    let until = Instant::now() + TIMEOUT;
    let id = loop {
        let items = it2(&["session", "list", "--json"]).unwrap_or_default();
        let items: Vec<Item> = serde_json::from_str(&items).unwrap_or_default();
        if let Some(item) = items.into_iter().find(|i| i.window_id == window) {
            break item.id;
        }
        if Instant::now() > until {
            return Err(format!("no session in the new window {window}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let command = format!("cd {} && claude", quote(folder));
    it2(&["session", "run", &command, "--session", &id]).ok_or("iTerm did not run the command")?;
    focus(&id);
    Ok(())
}

/// For the shell: nothing in the text has a special meaning.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn it2(args: &[&str]) -> Option<String> {
    let mut child = Command::new(IT2)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        out.read_to_string(&mut text).map(|_| text)
    });
    let until = Instant::now() + TIMEOUT;
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                log::warn!("it2 {} did not answer", args[..2].join(" "));
                break false;
            }
        }
    };
    let text = reader.join().ok()?.ok()?;
    ended.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_sessions_with_claude() {
        let json = r#"[
            {"id": "A", "name": "One", "window_id": "w", "formatted": "working\t\/Users\/me\/app"},
            {"id": "B", "name": "Shell", "formatted": "\t\/Users\/me"}
        ]"#;
        let sessions = read_sessions(json).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            (&*sessions[0].path, &*sessions[0].status),
            ("/Users/me/app", "working")
        );
        assert_eq!(read_sessions("no json"), None);
    }

    #[test]
    fn a_folder_name_cannot_run_a_command() {
        assert_eq!(quote("/a b/$(c)'; d"), r"'/a b/$(c)'\''; d'");
    }
}
