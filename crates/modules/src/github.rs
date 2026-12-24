//! `github.pulls`: the projects where the user works now. The first of these keys shows the project
//! of the last commit. The others show the projects with the most days of work in the last two
//! weeks. A tap opens the pull requests. The number is how many are open.
//!
//! Settings: `owners`, the users and organisations that count, and `@me`. It is enough on one key.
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

use serde_json::Value;

use crate::claude::{picture, projects::Projects};
use crate::draw;

pub const START: StartModule = StartModule {
    name: "github",
    types: &["github.pulls"],
    run,
};

const DAYS: u64 = 14;
/// How old the answer of GitHub can be while a key is on the screen, and while none is.
const EACH: Duration = Duration::from_secs(5 * 60);
const EACH_HIDDEN: Duration = Duration::from_secs(15 * 60);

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
        owners: BTreeSet::new(),
        repos: Vec::new(),
    };
    keys.repos = read(&keys.file);
    let mut known = keys.repos.clone();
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
                    Ok(found) => {
                        keys.found(&found);
                        known = found;
                    }
                    Err(e) => log::warn!("the projects of GitHub: {e}"),
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                asked = Some(Instant::now());
                waiting = true;
                let mail = mail.clone();
                let owners: Vec<String> = keys.owners.iter().cloned().collect();
                let known = known.clone();
                std::thread::spawn(move || {
                    let found = github::projects(&owners, &github::days_ago(DAYS), &known);
                    mail.send(Mail::Found(found))
                });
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
    owners: BTreeSet<String>,
    /// In the order of the keys.
    repos: Vec<Repo>,
    /// The last answer, so that the page is there at once after a start.
    file: PathBuf,
}

impl Keys {
    fn message(&mut self, message: ToModule) {
        match message {
            ToModule::Exists {
                instance, settings, ..
            } => {
                let owners = settings.get("owners").and_then(Value::as_array);
                let owners = owners.into_iter().flatten().filter_map(Value::as_str);
                self.owners.extend(owners.map(String::from));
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
        let repos = choose(&self.repos, found, self.keys.len(), &github::days_ago(DAYS));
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

/// First the project of the last commit, then those with the most days of work. One of those that
/// has a key already keeps it, because a hand learns its place.
fn choose(old: &[Repo], found: &[Repo], keys: usize, since: &str) -> Vec<Repo> {
    let mut found: Vec<&Repo> = found.iter().filter(|r| r.days_since(since) > 0).collect();
    found.sort_by_key(|r| std::cmp::Reverse((r.days_since(since), &r.last)));
    let Some(newest) = (0..found.len()).max_by_key(|i| &found[*i].last) else {
        return Vec::new();
    };
    let mut places = vec![found.remove(newest).clone()];
    found.truncate(keys.saturating_sub(1));
    let old: Vec<&Repo> = old.iter().take(keys).skip(1).collect();
    let stays = |name: &str| found.iter().find(|r| r.name == name);
    let mut new = found
        .iter()
        .filter(|r| !old.iter().any(|o| o.name == r.name));
    let kept = old
        .iter()
        .filter_map(|o| stays(&o.name).or_else(|| new.next()));
    places.extend(kept.map(|r| (*r).clone()));
    places.extend(new.map(|r| (*r).clone()));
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

    /// The name, the days of work in December, and the hour of the last commit on the last day.
    fn repo(name: &str, days: &[u32], hour: u32) -> Repo {
        let day = |d: &u32| format!("2026-12-{d:02}");
        let last = days.iter().max().map(day).unwrap_or_default();
        serde_json::from_value(serde_json::json!({
            "name": name, "open": 1, "pushed": "", "last": format!("{last}T{hour:02}:00:00Z"),
            "days": days.iter().map(day).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    fn names(repos: &[Repo]) -> String {
        repos.iter().map(|r| &*r.name).collect()
    }

    #[test]
    fn the_last_commit_is_first_and_then_the_most_days() {
        let found = [
            repo("a", &[20, 21], 9),
            repo("b", &[24], 9),
            repo("c", &[18, 19, 20], 9),
            repo("d", &[21], 9),
            repo("e", &[20], 9),
            repo("f", &[1, 2, 3, 4], 9),
        ];
        let since = "2026-12-10";
        assert_eq!(names(&choose(&[], &found, 9, since)), "bcade");
        assert_eq!(names(&choose(&[], &found, 3, since)), "bca");
        assert_eq!(names(&choose(&[], &[], 3, since)), "");
    }

    #[test]
    fn the_others_keep_their_key() {
        let since = "2026-12-10";
        let mut found = vec![
            repo("a", &[24], 9),
            repo("b", &[20, 21], 9),
            repo("c", &[19, 20], 9),
            repo("d", &[18, 19], 9),
        ];
        let old = choose(&[], &found, 4, since);
        assert_eq!(names(&old), "abcd");
        // Now the last commit is in "c", so "a" gets its key. "b" and "d" do not move.
        found[2] = repo("c", &[19, 20, 24], 10);
        assert_eq!(names(&choose(&old, &found, 4, since)), "cbad");
    }
}
