//! `github.pulls`: the projects where the user works now. The first of these keys shows the project
//! of the last commit. The others show the projects with the most days of work in the last two
//! weeks. A tap opens the pull requests. The number is how many are open.
//!
//! Without a login at GitHub the first key starts it, and shows the code to type.
//!
//! Settings: `login = "keydeck"` uses the login of keydeck also when `gh` has one. `owners`, the users and organisations that count, and `@me`. It is enough on one key.
//! The look of a project comes from the projects file, as on the Claude keys.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::github::Way;
use keydeck_platform::github::{self, Repo};
use keydeck_platform::github_login::{Login, INSTALL};
use keydeck_platform::open;
use keydeck_platform::web::Error;
use keydeck_render::Source;
use serde_json::Value;

use crate::claude::{picture, projects::Projects};
use crate::draw::{self, Paint};

pub const START: StartModule = StartModule {
    name: "github",
    types: &["github.pulls"],
    run,
};

const DAYS: u64 = 14;
/// How old the answer of GitHub can be while a key is on the screen, and while none is.
const EACH: Duration = Duration::from_secs(5 * 60);
const EACH_HIDDEN: Duration = Duration::from_secs(15 * 60);

/// What the first key shows in place of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Ready,
    Login,
    /// The code that the user must type.
    Code(String),
    /// It waits for GitHub.
    Loading,
    /// There is a login, but no project.
    Empty,
}

/// How long keydeck waits until the user chose the projects, and how often it looks.
const CHOOSE: Duration = Duration::from_secs(5 * 60);
const CHOOSE_EACH: Duration = Duration::from_secs(4);

enum Mail {
    Engine(ToModule),
    Found(Result<Vec<Repo>, Error>),
    Code(String),
    /// The user must choose the projects that keydeck can read.
    Choose,
    /// The login ended, good or not.
    LoggedIn(Result<(), Error>),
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
        mail: mail.clone(),
        state: State::Ready,
        logging_in: false,
        way: Way::Any,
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
                if let Ok(found) = &found {
                    known.clone_from(found);
                }
                keys.answer(found);
            }
            Ok(Mail::Code(code)) => keys.set(State::Code(code)),
            Ok(Mail::Choose) => keys.set(State::Empty),
            Ok(Mail::LoggedIn(result)) => {
                if keys.logged_in(result) {
                    asked = None;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                asked = Some(Instant::now());
                waiting = true;
                let mail = mail.clone();
                let owners: Vec<String> = keys.owners.iter().cloned().collect();
                let (known, way) = (known.clone(), keys.way);
                std::thread::spawn(move || {
                    let found = github::projects(way, &owners, &github::days_ago(DAYS), &known);
                    mail.send(Mail::Found(found))
                });
            }
            Ok(Mail::End) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Keys {
    outbox: Outbox,
    mail: Sender<Mail>,
    state: State,
    /// The user logs in now. An answer to an older question must not remove the code.
    logging_in: bool,
    way: Way,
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
                if settings.get("login").and_then(Value::as_str) == Some("keydeck") {
                    self.way = Way::Own;
                }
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
            } => self.tap(instance),
            ToModule::Gesture { .. } => {}
        }
    }

    fn tap(&mut self, instance: Instance) {
        let first = self.keys.keys().next() == Some(&instance);
        match &self.state {
            State::Login if first => {
                self.logging_in = true;
                self.set(State::Loading);
                let mail = self.mail.clone();
                std::thread::spawn(move || {
                    let result = log_in(&mail);
                    mail.send(Mail::LoggedIn(result))
                });
            }
            State::Code(_) | State::Loading if first => {}
            State::Empty if first => open_page(INSTALL.into()),
            _ => {
                if let Some(repo) = self.repo(instance) {
                    open_page(format!("https://github.com/{}/pulls", repo.name));
                }
            }
        }
    }

    fn set(&mut self, state: State) {
        if state != self.state {
            self.state = state;
            if let Some(&first) = self.keys.keys().next() {
                self.show(first);
            }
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
        let first = self.keys.keys().next() == Some(&instance);
        let picture = match self.repo(instance).cloned() {
            _ if first && self.state != State::Ready => state_picture(&self.state, down),
            Some(repo) => picture::pulls(&self.projects.look_of_repo(&repo.name), repo.open, down),
            None => draw::key("", false),
        };
        self.outbox
            .send(FromModule::SetPicture { instance, picture });
    }

    fn answer(&mut self, found: Result<Vec<Repo>, Error>) {
        match found {
            _ if self.logging_in => {}
            Ok(found) => self.found(&found),
            Err(Error::Login) => self.set(State::Login),
            Err(Error::Other(e)) => {
                log::warn!("the projects of GitHub: {e}");
                if self.state == State::Loading {
                    self.set(State::Empty);
                }
            }
        }
    }

    /// True when GitHub must be asked again at once.
    fn logged_in(&mut self, result: Result<(), Error>) -> bool {
        self.logging_in = false;
        if let Err(e) = &result {
            log::warn!("the login of GitHub: {e:?}");
        }
        self.set(if result.is_ok() {
            State::Loading
        } else {
            State::Login
        });
        result.is_ok()
    }

    fn found(&mut self, found: &[Repo]) {
        self.projects.reload();
        let repos = choose(&self.repos, found, self.keys.len(), &github::days_ago(DAYS));
        self.set(if repos.is_empty() {
            State::Empty
        } else {
            State::Ready
        });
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

fn state_picture(state: &State, down: bool) -> Source {
    let icon = |text: &str| {
        let svg = include_str!("../icons/github.svg");
        draw::icon(svg, Paint::Silver, 47.0, 44.0, 3.1) + &draw::label(text)
    };
    let content = match state {
        State::Login => icon("log in"),
        State::Empty => icon("add projects"),
        State::Code(code) => draw::code(code),
        State::Loading => icon("wait"),
        State::Ready => String::new(),
    };
    draw::key(&content, down)
}

/// Opens the page of GitHub, and waits until the user typed the code there and chose the projects.
fn log_in(mail: &Sender<Mail>) -> Result<(), Error> {
    let login = Login::new();
    let code = login.start()?;
    let _ = mail.send(Mail::Code(code.text.clone()));
    open_page(code.page.clone());
    login.wait(&code)?;
    if login.is_installed()? {
        return Ok(());
    }
    let _ = mail.send(Mail::Choose);
    open_page(INSTALL.into());
    // Before that, GitHub only gives the public projects.
    let until = Instant::now() + CHOOSE;
    while Instant::now() < until {
        std::thread::sleep(CHOOSE_EACH);
        if login.is_installed().unwrap_or(false) {
            break;
        }
    }
    Ok(())
}

fn open_page(url: String) {
    std::thread::spawn(move || {
        if let Err(e) = open::open(&url) {
            log::warn!("cannot open {url}: {e}");
        }
    });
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

    #[test]
    fn an_old_answer_does_not_remove_the_code() {
        let (outbox, _pictures) = Outbox::for_test();
        let folder = std::env::temp_dir().join(format!("keydeck-pulls-{}", std::process::id()));
        let mut keys = Keys {
            outbox,
            mail: channel().0,
            state: State::Ready,
            logging_in: false,
            way: Way::Own,
            file: folder.join("github.json"),
            projects: Projects::new(folder.clone()),
            keys: BTreeMap::from([(Instance(1), false)]),
            visible: BTreeSet::new(),
            owners: BTreeSet::new(),
            repos: Vec::new(),
        };
        keys.answer(Err(Error::Login));
        assert_eq!(keys.state, State::Login);
        keys.logging_in = true;
        keys.set(State::Code("ABCD-1234".into()));
        keys.answer(Err(Error::Login));
        assert_eq!(keys.state, State::Code("ABCD-1234".into()));
        keys.set(State::Empty);
        keys.answer(Ok(Vec::new()));
        assert_eq!(keys.state, State::Empty);
        assert!(!keys.logged_in(Err(Error::Other("no".into()))));
        assert_eq!(keys.state, State::Login);
        assert!(keys.logged_in(Ok(())));
        assert_eq!(keys.state, State::Loading);
        keys.answer(Ok(Vec::new()));
        assert_eq!(keys.state, State::Empty);
    }

    /// Saves the pictures in `target/github.png`, to look at them.
    #[test]
    fn the_login_pictures_are_drawn() {
        use keydeck_device::{fake::FakeSurface, Surface};
        let (surface, keypad) = FakeSurface::mx_keypad();
        let mut renderer = keydeck_render::Renderer::new();
        let states = [
            State::Login,
            State::Code("WDJB-MJHT".into()),
            State::Loading,
            State::Empty,
        ];
        for (key, state) in states.iter().enumerate() {
            let out = renderer
                .render(&state_picture(state, false), 118, 118)
                .unwrap();
            surface.show(key as u8, out.frames[0].0.clone()).unwrap();
        }
        keypad
            .save_png(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../target/github.png"
            ))
            .unwrap();
    }
}
