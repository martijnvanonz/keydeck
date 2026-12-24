//! `spotify.like`: a heart that is full when the user likes the song. A tap changes it.
//!
//! The module `spotify` tells it which track plays. The questions to the web interface of Spotify
//! go through a thread of their own, because an answer can take seconds.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use keydeck_engine::message::{FromModule, Instance};
use keydeck_engine::Outbox;
use keydeck_platform::spotify::Track;
use keydeck_platform::spotify_web::{Error, Library};
use keydeck_render::Source;

use crate::draw;

/// The user can also like a song in Spotify itself.
const CHECK: Duration = Duration::from_secs(20);
/// After a fault.
const CHECK_LATER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heart {
    /// Nothing plays, or it is no song: the DJ, a podcast, a file of the user.
    NoSong,
    Unknown,
    Liked(bool),
    Login,
    LoginBusy,
    Fault,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    Check(String),
    Set(String, bool),
    Login,
}

pub struct Ask {
    number: u64,
    client_id: String,
    work: Work,
}

pub struct Answer {
    number: u64,
    /// None after a login.
    result: Result<Option<bool>, Error>,
}

pub struct Likes {
    outbox: Outbox,
    ask: Sender<Ask>,
    /// The keys on the screen, and if they are down.
    keys: BTreeMap<Instance, bool>,
    client_id: String,
    song: Option<String>,
    heart: Heart,
    /// Of the last question. An answer to an older one says nothing any more.
    number: u64,
    waits: bool,
    next_check: Option<Instant>,
}

impl Likes {
    pub fn new(outbox: Outbox, answer: impl Fn(Answer) -> bool + Send + 'static) -> Self {
        let (ask, questions) = channel();
        std::thread::spawn(move || {
            let mut library = None;
            work(&questions, |ask| web(&mut library, ask), answer);
        });
        Self::with(outbox, ask)
    }

    fn with(outbox: Outbox, ask: Sender<Ask>) -> Self {
        Self {
            outbox,
            ask,
            keys: BTreeMap::new(),
            client_id: String::new(),
            song: None,
            heart: Heart::NoSong,
            number: 0,
            waits: false,
            next_check: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn has(&self, instance: Instance) -> bool {
        self.keys.contains_key(&instance)
    }

    pub fn appeared(&mut self, instance: Instance, client_id: &str) {
        if client_id.is_empty() {
            log::warn!("spotify.like needs settings = {{ client_id = \"...\" }}, see README.md");
        }
        self.client_id = client_id.into();
        self.keys.insert(instance, false);
        self.next_check = None;
        self.show();
    }

    pub fn disappeared(&mut self, instance: Instance) {
        self.keys.remove(&instance);
    }

    pub fn pushed(&mut self, instance: Instance, down: bool) {
        if let Some(key) = self.keys.get_mut(&instance) {
            *key = down;
            self.show();
        }
    }

    pub fn tap(&mut self) {
        match (self.heart, &self.song) {
            (Heart::Login, _) => {
                self.ask(Work::Login);
                self.set(Heart::LoginBusy);
            }
            (Heart::Liked(on), Some(song)) => {
                // It shows at once. The answer says if it is true.
                self.ask(Work::Set(song.clone(), !on));
                self.set(Heart::Liked(!on));
            }
            (Heart::Fault, _) => self.next_check = None,
            _ => {}
        }
    }

    /// Comes two times each second while a key is on the screen.
    pub fn track(&mut self, track: Option<&Track>, now: Instant) {
        if self.keys.is_empty() || self.client_id.is_empty() {
            return;
        }
        let song = track
            .map(|t| &t.id)
            .filter(|id| id.starts_with("spotify:track:"));
        if self.heart == Heart::LoginBusy {
            self.song = song.cloned();
            return;
        }
        if song != self.song.as_ref() {
            self.song = song.cloned();
            self.number += 1;
            self.waits = false;
            self.next_check = None;
            if self.heart != Heart::Login {
                self.set(if song.is_some() {
                    Heart::Unknown
                } else {
                    Heart::NoSong
                });
            }
        }
        if let Some(song) = &self.song {
            if !self.waits && self.next_check.is_none_or(|t| t <= now) {
                self.next_check = Some(now + CHECK);
                self.ask(Work::Check(song.clone()));
            }
        }
    }

    pub fn answer(&mut self, answer: Answer, now: Instant) {
        if answer.number != self.number {
            return;
        }
        self.waits = false;
        match answer.result {
            Ok(Some(on)) => self.set(Heart::Liked(on)),
            Ok(None) => {
                self.next_check = None;
                self.set(if self.song.is_some() {
                    Heart::Unknown
                } else {
                    Heart::NoSong
                });
            }
            Err(Error::Login) => self.set(Heart::Login),
            Err(Error::Other(e)) => {
                log::warn!("the likes of Spotify: {e}");
                self.next_check = Some(now + CHECK_LATER);
                // After a login that failed, a tap must start it again.
                self.set(if self.heart == Heart::LoginBusy {
                    Heart::Login
                } else {
                    Heart::Fault
                });
            }
        }
    }

    fn ask(&mut self, work: Work) {
        self.number += 1;
        self.waits = true;
        let _ = self.ask.send(Ask {
            number: self.number,
            client_id: self.client_id.clone(),
            work,
        });
    }

    fn set(&mut self, heart: Heart) {
        if heart != self.heart {
            self.heart = heart;
            self.show();
        }
    }

    fn show(&self) {
        for (&instance, &down) in &self.keys {
            let picture = picture(self.heart, down);
            self.outbox
                .send(FromModule::SetPicture { instance, picture });
        }
    }
}

fn picture(heart: Heart, down: bool) -> Source {
    const HEART: &str =
        "M58 85 C22 61 24 35 42 33 C51 32 56 38 58 44 C60 38 65 32 74 33 C92 35 94 61 58 85 Z";
    let line = |colour: &str| {
        format!("<path d='{HEART}' fill='none' stroke='{colour}' stroke-width='6' stroke-linejoin='round'/>")
    };
    let small = |text: &str| {
        let heart = line("#8a8d99");
        format!(
            "<g transform='translate(17.4 6) scale(0.7)'>{heart}</g>{}",
            draw::label(text)
        )
    };
    let content = match heart {
        Heart::Liked(true) => format!(
            "<path d='{HEART}' fill='#1ed760' stroke='#1ed760' stroke-width='6' stroke-linejoin='round'/>"
        ),
        Heart::Liked(false) => line("#fff"),
        Heart::NoSong | Heart::Unknown => line("#4a4c57"),
        Heart::Login => small("log in"),
        Heart::LoginBusy => small("see browser"),
        Heart::Fault => small("no answer"),
    };
    draw::tile(draw::DARK, &content, down)
}

/// Does the questions one after the other, until the module ends.
fn work(
    questions: &Receiver<Ask>,
    mut web: impl FnMut(&Ask) -> Result<Option<bool>, Error>,
    answer: impl Fn(Answer) -> bool,
) {
    while let Ok(mut ask) = questions.recv() {
        // After fast skips only the last song counts. A change of a like is never left out.
        while matches!(ask.work, Work::Check(_)) {
            match questions.try_recv() {
                Ok(newer) => ask = newer,
                Err(_) => break,
            }
        }
        let result = web(&ask);
        let number = ask.number;
        if !answer(Answer { number, result }) {
            return;
        }
    }
}

fn web(library: &mut Option<(String, Library)>, ask: &Ask) -> Result<Option<bool>, Error> {
    if library.as_ref().is_none_or(|(id, _)| *id != ask.client_id) {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let file = home.join(".config/keydeck/spotify-login");
        *library = Some((ask.client_id.clone(), Library::new(&ask.client_id, file)));
    }
    let Some((_, library)) = library else {
        return Err(Error::Login);
    };
    match &ask.work {
        Work::Check(song) => library.is_liked(song).map(Some),
        Work::Set(song, on) => library.like(song, *on).map(|()| Some(*on)),
        Work::Login => library.login().map(|()| None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Instance = Instance(1);

    fn song(id: &str) -> Track {
        Track {
            playing: true,
            id: format!("spotify:track:{id}"),
            artwork: None,
            dj: false,
        }
    }

    struct Test {
        likes: Likes,
        asked: Receiver<Ask>,
        now: Instant,
    }

    impl Test {
        fn new() -> Self {
            let (ask, asked) = channel();
            let mut likes = Likes::with(Outbox::for_test().0, ask);
            likes.appeared(KEY, "id");
            let now = Instant::now();
            Self { likes, asked, now }
        }

        fn play(&mut self, id: &str) {
            self.likes.track(Some(&song(id)), self.now);
        }

        fn asked(&self) -> Option<Work> {
            self.asked.try_recv().ok().map(|a| a.work)
        }

        fn answer(&mut self, number: u64, result: Result<Option<bool>, Error>) {
            self.likes.answer(Answer { number, result }, self.now);
        }
    }

    #[test]
    fn a_tap_changes_the_like_at_once() {
        let mut t = Test::new();
        t.play("a");
        assert_eq!(t.asked(), Some(Work::Check("spotify:track:a".into())));
        // No new question while it waits.
        t.play("a");
        assert_eq!(t.asked(), None);
        t.likes.tap();
        assert_eq!(t.asked(), None);
        t.answer(t.likes.number, Ok(Some(false)));
        t.likes.tap();
        assert_eq!(t.likes.heart, Heart::Liked(true));
        assert_eq!(t.asked(), Some(Work::Set("spotify:track:a".into(), true)));
        t.answer(t.likes.number, Err(Error::Other("no net".into())));
        assert_eq!(t.likes.heart, Heart::Fault);
    }

    #[test]
    fn an_answer_for_the_song_before_is_not_used() {
        let mut t = Test::new();
        t.play("a");
        let old = t.likes.number;
        t.play("b");
        t.answer(old, Ok(Some(true)));
        assert_eq!(t.likes.heart, Heart::Unknown);
        t.answer(t.likes.number, Ok(Some(false)));
        assert_eq!(t.likes.heart, Heart::Liked(false));
    }

    #[test]
    fn the_first_tap_without_a_login_starts_it() {
        let mut t = Test::new();
        t.play("a");
        t.answer(t.likes.number, Err(Error::Login));
        t.asked();
        t.likes.tap();
        assert_eq!(t.asked(), Some(Work::Login));
        // A second tap and another song do not disturb it.
        t.likes.tap();
        t.play("b");
        assert_eq!(t.asked(), None);
        t.answer(t.likes.number, Ok(None));
        t.play("b");
        assert_eq!(t.asked(), Some(Work::Check("spotify:track:b".into())));
    }

    #[test]
    fn the_dj_and_podcasts_have_no_like() {
        let mut t = Test::new();
        let mut track = song("a");
        track.id = "spotify:episode:1".into();
        t.likes.track(Some(&track), t.now);
        t.likes.tap();
        assert_eq!((t.asked(), t.likes.heart), (None, Heart::NoSong));
    }

    #[test]
    fn fast_skips_ask_one_time_but_a_change_always_goes() {
        let (tx, rx) = channel();
        let works = [
            Work::Check("a".into()),
            Work::Set("a".into(), true),
            Work::Check("b".into()),
            Work::Check("c".into()),
        ];
        for (n, work) in works.into_iter().enumerate() {
            let client_id = String::new();
            let number = n as u64;
            tx.send(Ask {
                number,
                client_id,
                work,
            })
            .unwrap();
        }
        drop(tx);
        let done = std::cell::RefCell::new(Vec::new());
        work(
            &rx,
            |_| Ok(None),
            |a| {
                done.borrow_mut().push(a.number);
                true
            },
        );
        assert_eq!(done.into_inner(), [1, 3]);
    }

    /// Also saves the pictures in `target/like.png`, to look at them.
    #[test]
    fn each_state_has_its_picture() {
        use keydeck_device::{fake::FakeSurface, Surface};
        let (surface, keypad) = FakeSurface::mx_keypad();
        let mut renderer = keydeck_render::Renderer::new();
        let hearts = [
            Heart::Liked(true),
            Heart::Liked(false),
            Heart::NoSong,
            Heart::Login,
            Heart::LoginBusy,
            Heart::Fault,
        ];
        for (key, heart) in hearts.into_iter().enumerate() {
            let out = renderer.render(&picture(heart, false), 118, 118).unwrap();
            surface.show(key as u8, out.frames[0].0.clone()).unwrap();
        }
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/like.png");
        keypad.save_png(file).unwrap();
    }
}
