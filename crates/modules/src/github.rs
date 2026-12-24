//! `github.pulls`: the projects where the user is most active. The first of these keys shows the
//! most active one, and so on. A tap opens its pull requests. The number is how many are open.
//!
//! The look of a project comes from the projects file, as on the Claude keys.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::github::{self, Repo};
use keydeck_platform::open;

use crate::claude::{picture, projects::Projects};
use crate::draw;

pub const START: StartModule = StartModule {
    name: "github",
    types: &["github.pulls"],
    run,
};

const DAYS: u64 = 30;
/// How old the answer of GitHub can be while a key is on the screen, and while none is.
const EACH: Duration = Duration::from_secs(5 * 60);
const EACH_HIDDEN: Duration = Duration::from_secs(60 * 60);

enum Mail {
    Engine(ToModule),
    Found(Result<Vec<Repo>, String>),
    End,
}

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
    let mut keys = Keys {
        outbox,
        file: home.join("Library/Caches/keydeck/github.json"),
        projects: Projects::new(home),
        keys: BTreeMap::new(),
        visible: BTreeSet::new(),
        repos: Vec::new(),
    };
    keys.repos = read(&keys.file);
    let mut asked: Option<Instant> = None;
    let mut waiting = false;
    loop {
        let each = if keys.visible.is_empty() {
            EACH_HIDDEN
        } else {
            EACH
        };
        let next = (!keys.keys.is_empty() && !waiting)
            .then(|| asked.map_or_else(Instant::now, |t| t + each));
        let message = match next {
            None => all.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => all.recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        match message {
            Ok(Mail::Engine(message)) => keys.message(message),
            Ok(Mail::Found(found)) => {
                waiting = false;
                match found {
                    Ok(found) => keys.found(&found),
                    Err(e) => log::warn!("the projects of GitHub: {e}"),
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                asked = Some(Instant::now());
                waiting = true;
                let mail = mail.clone();
                std::thread::spawn(move || mail.send(Mail::Found(github::active(DAYS))));
            }
            Ok(Mail::End) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Keys {
    outbox: Outbox,
    projects: Projects,
    /// All keys, and if they are down.
    keys: BTreeMap<Instance, bool>,
    visible: BTreeSet<Instance>,
    /// In the order of the keys.
    repos: Vec<Repo>,
    /// The last answer, so that the page is there at once after a start.
    file: PathBuf,
}

impl Keys {
    fn message(&mut self, message: ToModule) {
        match message {
            ToModule::Exists { instance, .. } => {
                self.keys.insert(instance, false);
                self.show(instance);
            }
            ToModule::Appeared { instance, .. } => {
                self.visible.insert(instance);
                if self.keys.insert(instance, false).is_none() {
                    self.show(instance);
                }
            }
            ToModule::Disappeared { instance } => {
                self.visible.remove(&instance);
            }
            ToModule::Down { instance } => self.light(instance, true),
            ToModule::Up { instance } => self.light(instance, false),
            ToModule::Gesture {
                instance,
                gesture: Gesture::Tap,
                ..
            } => {
                if let Some(repo) = self.repo(instance) {
                    let url = format!("https://github.com/{}/pulls", repo.name);
                    std::thread::spawn(move || {
                        if let Err(e) = open::open(&url) {
                            log::warn!("cannot open {url}: {e}");
                        }
                    });
                }
            }
            ToModule::Gesture { .. } => {}
        }
    }

    fn repo(&self, instance: Instance) -> Option<&Repo> {
        let place = self.keys.keys().position(|i| *i == instance)?;
        self.repos.get(place)
    }

    fn light(&mut self, instance: Instance, down: bool) {
        if let Some(key) = self.keys.get_mut(&instance) {
            *key = down;
            self.show(instance);
        }
    }

    fn show(&mut self, instance: Instance) {
        let down = self.keys.get(&instance) == Some(&true);
        let picture = match self.repo(instance).cloned() {
            Some(repo) => picture::pulls(&self.projects.look_of_repo(&repo.name), repo.open, down),
            None => draw::key("", false),
        };
        self.outbox
            .send(FromModule::SetPicture { instance, picture });
    }

    fn found(&mut self, found: &[Repo]) {
        self.projects.reload();
        let repos = place(&self.repos, found, self.keys.len());
        if repos == self.repos {
            return;
        }
        self.repos = repos;
        save(&self.file, &self.repos);
        for instance in self.keys.keys().copied().collect::<Vec<_>>() {
            self.show(instance);
        }
    }
}

/// The most active projects. One that has a key already keeps it, because a hand learns its place.
fn place(old: &[Repo], found: &[Repo], keys: usize) -> Vec<Repo> {
    let best = &found[..found.len().min(keys)];
    let stays = |name: &str| best.iter().find(|r| r.name == name);
    let mut new = best
        .iter()
        .filter(|r| !old.iter().take(keys).any(|o| o.name == r.name));
    let mut places: Vec<Repo> = old
        .iter()
        .take(keys)
        .filter_map(|o| stays(&o.name).or_else(|| new.next()))
        .cloned()
        .collect();
    places.extend(new.cloned());
    places
}

fn read(file: &Path) -> Vec<Repo> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(file: &Path, repos: &[Repo]) {
    let write = || -> std::io::Result<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(file, serde_json::to_string(repos)?)
    };
    if let Err(e) = write() {
        log::warn!("cannot save {}: {e}", file.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repos(names: &str) -> Vec<Repo> {
        let repo = |c: char| Repo {
            name: c.into(),
            open: 1,
        };
        names.chars().map(repo).collect()
    }

    #[test]
    fn a_project_keeps_its_key_while_it_is_active() {
        assert_eq!(place(&[], &repos("abcd"), 3), repos("abc"));
        // The order changed, but the same three are the best.
        assert_eq!(place(&repos("abc"), &repos("cbad"), 3), repos("abc"));
        // "b" is not active any more, so "d" gets its key.
        assert_eq!(place(&repos("abc"), &repos("dcab"), 3), repos("adc"));
        assert_eq!(place(&repos("abc"), &repos("a"), 3), repos("a"));
        assert_eq!(place(&repos("ab"), &repos("abcd"), 4), repos("abcd"));
        // The number of open pull requests is always the new one.
        let mut found = repos("ba");
        found[0].open = 7;
        assert_eq!(place(&repos("ab"), &found, 2)[1].open, 7);
    }
}
