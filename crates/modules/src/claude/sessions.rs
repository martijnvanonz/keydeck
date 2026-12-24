//! What the sessions do, from the words of iTerm to the state on the key.

use std::path::Path;

use keydeck_platform::iterm::{self, Session, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Working,
    /// Claude needs an answer.
    Waiting,
    /// The turn is done, but subagents still run and Claude comes back.
    Background,
    Done,
    Error,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    pub path: String,
    pub state: State,
    pub subagents: u32,
    pub others: u32,
}

/// Asks iTerm for all sessions. None when it does not answer.
pub fn read(home: &Path) -> Option<Vec<Info>> {
    let info = |session: Session| {
        // The list does not say enough for these two.
        let more = matches!(&*session.status, "background" | "done")
            .then(|| iterm::status(&session.id))
            .flatten()
            .filter(|s| s.status.is_some());
        if more.is_none() && session.status == "background" {
            return None;
        }
        let more = more.unwrap_or(Status {
            status: Some(session.status.clone()),
            ..Status::default()
        });
        let agents = subagents(home, &session.id, more.status.as_deref() == Some("done"));
        Some(understand(session, &more, agents))
    };
    Some(iterm::sessions()?.into_iter().filter_map(info).collect())
}

fn understand(session: Session, more: &Status, agents: u32) -> Info {
    let tasks = more.background_tasks.unwrap_or(0);
    let subagents = agents.min(tasks);
    let state = match more.status.as_deref().unwrap_or_default() {
        "working" => State::Working,
        "waiting" => State::Waiting,
        "error" => State::Error,
        "background" if more.turn_open == Some(true) => State::Working,
        "background" if subagents > 0 => State::Background,
        // Shells and monitors alone do not keep Claude busy.
        "background" => State::Done,
        "done" if more.detail.as_deref().is_some_and(is_question) => State::Waiting,
        "done" => State::Done,
        _ => State::Idle,
    };
    Info {
        id: session.id,
        path: session.path,
        state,
        subagents,
        others: tasks - subagents,
    }
}

/// Markdown and closing marks after the question mark do not count.
fn is_question(text: &str) -> bool {
    let end: &[char] = &[
        ' ', '\n', '\r', '\t', '*', '_', '`', ')', '"', '\'', '”', '’',
    ];
    text.trim_end_matches(end).ends_with('?')
}

/// The hook of ClaudeDeck keeps one file for each subagent that runs, in a folder for each session.
/// A subagent that stopped without its hook leaves a file, so a session that is done clears them.
fn subagents(home: &Path, id: &str, done: bool) -> u32 {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return 0;
    }
    let folder = home.join(".config/logi-desk/subagents").join(id);
    if done {
        let _ = std::fs::remove_dir_all(folder);
        return 0;
    }
    std::fs::read_dir(folder).map_or(0, |files| files.count() as u32)
}

/// Keeps each session on its place. A new one comes last, and the others move up when one closes.
pub fn update(old: &mut Vec<Info>, mut new: Vec<Info>) {
    let mut next: Vec<Info> = Vec::with_capacity(new.len());
    for session in old.iter() {
        if let Some(at) = new.iter().position(|n| n.id == session.id) {
            next.push(new.remove(at));
        }
    }
    next.append(&mut new);
    *old = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(status: &str, open: bool, tasks: u32, agents: u32, detail: &str) -> State {
        let session = Session {
            id: "a".into(),
            name: String::new(),
            path: String::new(),
            status: status.into(),
        };
        let more = Status {
            status: Some(status.into()),
            detail: Some(detail.into()),
            turn_open: Some(open),
            background_tasks: Some(tasks),
        };
        understand(session, &more, agents).state
    }

    #[test]
    fn the_state_is_the_same_as_in_claude_deck() {
        assert_eq!(state("working", true, 0, 0, ""), State::Working);
        assert_eq!(state("background", true, 2, 1, ""), State::Working);
        assert_eq!(state("background", false, 2, 1, ""), State::Background);
        assert_eq!(state("background", false, 2, 0, "Ok?"), State::Done);
        assert_eq!(state("done", false, 0, 0, "Ready."), State::Done);
        assert_eq!(
            state("done", false, 0, 0, "Shall I start?**\n"),
            State::Waiting
        );
        assert_eq!(state("idle", false, 0, 0, ""), State::Idle);
        assert_eq!(state("something new", false, 0, 0, ""), State::Idle);
    }

    #[test]
    fn the_sessions_move_up_and_a_new_one_comes_last() {
        let all = |ids: &str| -> Vec<Info> {
            let info = |id: char| Info {
                id: id.into(),
                path: String::new(),
                state: State::Idle,
                subagents: 0,
                others: 0,
            };
            ids.chars().map(info).collect()
        };
        let mut sessions = all("abc");
        update(&mut sessions, all("dca"));
        let ids: String = sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, "acd");
    }

    #[test]
    fn a_strange_session_id_touches_no_folder() {
        assert_eq!(subagents(Path::new("/"), "../..", true), 0);
        assert_eq!(subagents(Path::new("/"), "", true), 0);
    }
}
