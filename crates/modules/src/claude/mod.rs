//! The Claude Code sessions in iTerm2.
//!
//! `claude.session`: the first of these keys shows the first session, the second key the second, and
//! so on. A tap goes to the session. `claude.new`: a list of projects; a tap on one starts Claude Code.

pub mod picture;
pub mod projects;
mod sessions;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ListItem, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::{glow, iterm};
use serde_json::{Map, Value};

use picture::View;
use projects::Projects;
use sessions::Info;

pub const START: StartModule = StartModule {
    name: "claude",
    types: &["claude.session", "claude.new"],
    run,
};

/// How often iTerm is asked while a session key is on the screen.
const EACH: Duration = Duration::from_secs(2);
/// While they are hidden, so that the page is ready when it opens.
const EACH_HIDDEN: Duration = Duration::from_secs(15);
/// After this many times without an answer, iTerm is seen as closed.
const MAX_SILENT: u32 = 3;
/// A key of the list. It cannot be in the settings file.
const PROJECT: &str = "project";

enum Mail {
    Engine(ToModule),
    Sessions(Option<Vec<Info>>),
    End,
}

enum Key {
    /// What it shows now. None before the first answer of iTerm.
    Session(Option<Shown>),
    New,
    Project(String),
}

#[derive(PartialEq)]
struct Shown(Option<(String, View)>);

fn run(inbox: Receiver<ToModule>, outbox: Outbox) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let (mail, all) = channel();
    let engine = mail.clone();
    std::thread::spawn(move || {
        for message in inbox {
            if engine.send(Mail::Engine(message)).is_err() {
                return;
            }
        }
        let _ = engine.send(Mail::End);
    });
    // iTerm needs time to answer. A push must not wait for that.
    let (ask, asked) = channel::<()>();
    let folder = home.clone();
    std::thread::spawn(move || {
        for () in asked {
            if mail.send(Mail::Sessions(sessions::read(&folder))).is_err() {
                return;
            }
        }
    });
    Claude {
        outbox,
        ask,
        projects: Projects::new(home),
        keys: BTreeMap::new(),
        visible: BTreeSet::new(),
        sessions: None,
        silent: 0,
        waiting: false,
        next: None,
        list_owner: None,
    }
    .run(&all);
}

struct Claude {
    outbox: Outbox,
    ask: Sender<()>,
    projects: Projects,
    /// The keys of the settings, and those of the list while it is open.
    keys: BTreeMap<Instance, Key>,
    /// The session keys on the screen.
    visible: BTreeSet<Instance>,
    /// None before the first answer.
    sessions: Option<Vec<Info>>,
    silent: u32,
    /// iTerm is asked and did not answer yet.
    waiting: bool,
    /// When iTerm must be asked again.
    next: Option<Instant>,
    /// The plus key that opened the list.
    list_owner: Option<Instance>,
}

impl Claude {
    fn run(mut self, all: &Receiver<Mail>) {
        loop {
            let mail = match self.next {
                None => all.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(t) => all.recv_timeout(t.saturating_duration_since(Instant::now())),
            };
            match mail {
                Ok(Mail::Engine(message)) => self.message(message),
                Ok(Mail::Sessions(found)) => self.found(found),
                Err(RecvTimeoutError::Timeout) => self.ask(),
                Ok(Mail::End) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn ask(&mut self) {
        self.next = None;
        if !self.waiting && self.has_session_keys() {
            self.waiting = self.ask.send(()).is_ok();
        }
    }

    fn has_session_keys(&self) -> bool {
        self.keys.values().any(|k| matches!(k, Key::Session(_)))
    }

    fn found(&mut self, found: Option<Vec<Info>>) {
        self.waiting = false;
        let each = if self.visible.is_empty() {
            EACH_HIDDEN
        } else {
            EACH
        };
        self.next = self.has_session_keys().then(|| Instant::now() + each);
        match found {
            Some(found) => {
                self.silent = 0;
                sessions::update(self.sessions.get_or_insert_default(), found);
            }
            None => {
                self.silent += 1;
                if self.silent >= MAX_SILENT {
                    self.sessions = Some(Vec::new());
                }
            }
        }
        self.projects.reload();
        self.show_sessions();
    }

    /// Sends the pictures of the session keys that changed.
    fn show_sessions(&mut self) {
        let Some(sessions) = &self.sessions else {
            return;
        };
        let mut sessions = sessions.iter();
        for (instance, key) in &mut self.keys {
            let Key::Session(shown) = key else { continue };
            let now = Shown(sessions.next().map(|s| {
                let view = View {
                    look: self.projects.look(&s.path),
                    state: s.state,
                    subagents: s.subagents,
                    others: s.others,
                };
                (s.id.clone(), view)
            }));
            let view = |s: &Shown| s.0.as_ref().map(|(_, view)| view.clone());
            if shown.as_ref().map(view) != Some(view(&now)) {
                let picture = view(&now).map_or_else(picture::empty, |v| picture::session(&v));
                self.outbox.send(FromModule::SetPicture {
                    instance: *instance,
                    picture,
                });
            }
            *shown = Some(now);
        }
    }

    fn message(&mut self, message: ToModule) {
        match message {
            ToModule::Exists {
                instance, key_type, ..
            } => {
                let key = if key_type == "session" {
                    Key::Session(None)
                } else {
                    Key::New
                };
                self.keys.insert(instance, key);
                self.light(instance, false);
                self.ask();
            }
            ToModule::Appeared {
                instance, key_type, ..
            } if key_type == "session" => {
                // It already shows the last state.
                self.keys.entry(instance).or_insert(Key::Session(None));
                self.visible.insert(instance);
                self.ask();
            }
            ToModule::Appeared {
                instance,
                key_type,
                settings,
                ..
            } => {
                let path = settings.get("path").and_then(Value::as_str);
                let key = match (&*key_type, path) {
                    ("new", _) => Key::New,
                    (PROJECT, Some(path)) => Key::Project(path.into()),
                    _ => return,
                };
                self.keys.insert(instance, key);
                self.light(instance, false);
            }
            ToModule::Disappeared { instance } => {
                self.visible.remove(&instance);
                if matches!(self.keys.get(&instance), Some(Key::Project(_))) {
                    self.keys.remove(&instance);
                }
            }
            ToModule::Down { instance } => self.light(instance, true),
            ToModule::Up { instance } => self.light(instance, false),
            ToModule::Gesture {
                instance,
                gesture: Gesture::Tap,
                ..
            } => self.tap(instance),
            ToModule::Gesture { .. } => {}
        }
    }

    /// Draws a plus key or a project key. A session key does not change when it is down.
    fn light(&mut self, instance: Instance, lit: bool) {
        let picture = match self.keys.get(&instance) {
            Some(Key::New) => picture::plus(lit),
            Some(Key::Project(path)) => picture::project(&self.projects.look(path), lit),
            Some(Key::Session(_)) | None => return,
        };
        self.outbox
            .send(FromModule::SetPicture { instance, picture });
    }

    fn tap(&mut self, instance: Instance) {
        match self.keys.get(&instance) {
            Some(Key::Session(Some(Shown(Some((id, view)))))) => {
                let (id, colour) = (id.clone(), picture::hex(view.look.colour));
                std::thread::spawn(move || {
                    iterm::focus(&id);
                    glow::start(&colour);
                });
            }
            Some(Key::New) => {
                self.projects.reload();
                self.list_owner = Some(instance);
                let item = |path: String| ListItem {
                    key_type: PROJECT.into(),
                    settings: Map::from_iter([("path".to_string(), path.into())]),
                };
                let items = self.projects.folders().into_iter().map(item).collect();
                self.outbox.send(FromModule::OpenList { instance, items });
            }
            Some(Key::Project(path)) => {
                let path = path.clone();
                std::thread::spawn(move || {
                    if let Err(e) = iterm::start_claude(&path) {
                        log::warn!("cannot start Claude Code in {path}: {e}");
                    }
                });
                if let Some(instance) = self.list_owner.take() {
                    self.outbox.send(FromModule::CloseList { instance });
                }
            }
            Some(Key::Session(_)) | None => {}
        }
    }
}
