//! `spotify.disc`: the album picture of Spotify as a record that turns while the music plays.
//!
//! A tap is play or pause. The actions of a gesture are `play_pause`, `next` and `previous`.
//! At full speed the engine turns the record. This module only draws while something changes:
//! the record starts, stops, or makes room for the next one.

use std::collections::{BTreeSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::spotify::{self, Action, Track, Watch};
use keydeck_render::{Frame, Source, Still};
use serde_json::Value;

use crate::draw::{self, START as TILE};
use crate::like::{self, Likes};

pub const START: StartModule = StartModule {
    name: "spotify",
    types: &["spotify.disc", "spotify.like"],
    run,
};

/// One tick of the engine.
const FRAME: Duration = Duration::from_millis(34);
/// The pictures of one turn, which takes three seconds.
const STEPS: u32 = 88;
const STEP: f64 = 360.0 / STEPS as f64;
/// The record gets to a new speed in about one second.
const EASE: f64 = 0.35;
/// The time in which the old record rolls out and the new one rolls in.
const CHANGE: f64 = 0.7;
/// After a tap, Spotify needs a moment before its answers are right.
const TRUST_TAP: Duration = Duration::from_millis(900);
const HISTORY: usize = 100;
/// A new track within this time after a skip comes from that skip.
const SKIP: Duration = Duration::from_secs(3);

/// The last skip from any key, also one of the module `media`: back or not, and when.
static SKIPPED: Mutex<Option<(bool, Instant)>> = Mutex::new(None);

/// Tells the record to which side it must roll.
pub fn skipped(back: bool) {
    *SKIPPED.lock().unwrap() = Some((back, Instant::now()));
}
const ART_SIZE: u32 = 112;

enum Mail {
    Engine(ToModule),
    Track(Option<Track>),
    Art(String, Option<Vec<u8>>),
    Like(like::Answer),
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Art {
    None,
    Dj,
    Picture(Arc<[u8]>),
}

struct Change {
    from: Art,
    /// The new record comes from the left.
    back: bool,
    begin: Instant,
}

struct Disc {
    art: Art,
    playing: bool,
    /// In degrees.
    angle: f64,
    /// 0 is stopped, 1 is full speed.
    speed: f64,
    change: Option<Change>,
    /// The record that rolls in after this change, and if it goes back.
    next: Option<(Art, bool)>,
    /// The time of the last frame that this module drew.
    last: Instant,
    /// Since when the engine turns the record. The angle is the one at that moment.
    turning: Option<Instant>,
}

impl Disc {
    fn new(now: Instant) -> Self {
        Self {
            art: Art::None,
            playing: false,
            angle: 0.0,
            speed: 0.0,
            change: None,
            next: None,
            last: now,
            turning: None,
        }
    }

    fn target(&self) -> f64 {
        f64::from(u8::from(self.playing && self.art != Art::None))
    }

    /// Nothing changes: the engine can show it alone.
    fn is_steady(&self) -> bool {
        self.change.is_none() && self.speed == self.target()
    }

    /// Takes the record back from the engine, at the angle where it is now.
    fn take(&mut self, now: Instant) {
        if let Some(since) = self.turning.take() {
            let steps = (now - since).as_secs_f64() / FRAME.as_secs_f64();
            self.angle = (self.angle + steps * STEP) % 360.0;
        }
        self.last = now;
    }

    fn step(&mut self, now: Instant) {
        let seconds = (now - self.last).as_secs_f64().min(0.5);
        self.last = now;
        let target = self.target();
        self.speed += (target - self.speed) * (1.0 - (-seconds / EASE).exp());
        if (target - self.speed).abs() < 0.01 {
            self.speed = target;
        }
        self.angle = (self.angle + self.speed * STEP * seconds / FRAME.as_secs_f64()) % 360.0;
        let over = |c: &Change| (now - c.begin).as_secs_f64() >= CHANGE;
        if self.change.as_ref().is_some_and(over) {
            self.change = None;
            if let Some((art, back)) = self.next.take() {
                self.swap(art, back, now);
            }
        }
    }

    /// Goes to the newest state without a movement.
    fn settle(&mut self) {
        self.change = None;
        if let Some((art, _)) = self.next.take() {
            self.art = art;
        }
        self.speed = self.target();
    }

    fn swap(&mut self, art: Art, back: bool, now: Instant) {
        if self.change.is_some() {
            // A roll always goes to its end. Of more new records only the last one follows.
            self.next = (art != self.art).then_some((art, back));
            return;
        }
        self.take(now);
        let from = std::mem::replace(&mut self.art, art);
        self.change = Some(Change {
            from,
            back,
            begin: now,
        });
    }

    /// The picture for now. A steady turn is an animation for the engine.
    fn picture(&mut self, now: Instant) -> Source {
        if let Some(change) = &self.change {
            let at = ((now - change.begin).as_secs_f64() / CHANGE).clamp(0.0, 1.0);
            // A slow start and a slow end.
            let at = at * at * (3.0 - 2.0 * at);
            let side = if change.back { 1.0 } else { -1.0 };
            // A record that rolls one key further turns by this angle.
            let roll = (116.0f64 / 55.0).to_degrees();
            let old = record(
                &change.from,
                side * 116.0 * at,
                self.angle + side * roll * at,
                self.speed,
            );
            let rest = 1.0 - at;
            let new = record(
                &self.art,
                -side * 116.0 * rest,
                self.angle - side * roll * rest,
                self.speed,
            );
            return Source::svg(key(&(old + &new)));
        }
        let still = |angle, speed| Still::Svg(key(&record(&self.art, 0.0, angle, speed)));
        if !(self.is_steady() && self.speed > 0.0) {
            return Source::Still(still(self.angle, self.speed));
        }
        // Whole steps give the same pictures in each turn, and those are drawn one time.
        let first = (self.angle / STEP).round() as u32 % STEPS;
        self.angle = f64::from(first) * STEP;
        self.turning = Some(now);
        turn(&self.art, first)
    }
}

/// One full turn, from this step.
fn turn(art: &Art, first: u32) -> Source {
    let still = |step| Still::Svg(key(&record(art, 0.0, f64::from(step) * STEP, 1.0)));
    let frames = (0..STEPS)
        .map(|n| Frame {
            picture: still((first + n) % STEPS),
            millis: FRAME.as_millis() as u32,
        })
        .collect();
    Source::Animation {
        frames,
        calm: Some(still(0)),
        restart: true,
    }
}

fn key(content: &str) -> String {
    format!("{TILE}<defs><clipPath id='disc'><circle cx='58' cy='58' r='55'/></clipPath></defs>{content}</svg>")
}

fn record(art: &Art, x: f64, angle: f64, speed: f64) -> String {
    let dark = 0.45 * (1.0 - speed);
    let shade = format!("<circle cx='58' cy='58' r='55' fill='#000' fill-opacity='{dark:.3}'/>");
    let hole = "<circle cx='58' cy='58' r='11' fill='#000' fill-opacity='0.55'/><circle cx='58' cy='58' r='5.5' fill='#000'/>";
    let content = match art {
        Art::None => format!("<circle cx='58' cy='58' r='55' fill='#17181e'/><g fill='none' stroke='#23252d' stroke-width='1.5'><circle cx='58' cy='58' r='40'/><circle cx='58' cy='58' r='28'/></g>{hole}"),
        Art::Picture(picture) => format!(
            "<g clip-path='url(#disc)'><g transform='rotate({angle:.2} 58 58)'>{}</g></g>{shade}{hole}",
            draw::picture(picture, 58, ART_SIZE as i32)
        ),
        // A blue record with a green ring that pulses, and a small ring that goes around in it.
        Art::Dj => {
            let pulse = ((angle * 3.0).to_radians().sin() + 1.0) / 2.0;
            let ring = 27.0 + 5.0 * pulse;
            format!(
                "<circle cx='58' cy='58' r='55' fill='#2456c4'/><circle cx='58' cy='40' r='40' fill='#4f83f0' fill-opacity='0.35'/>\
                 <g fill='none' stroke='#63e38f'><circle cx='58' cy='58' r='{:.2}' stroke-opacity='{:.2}' stroke-width='10'/>\
                 <circle cx='58' cy='58' r='{ring:.2}' stroke-width='6.5'/>\
                 <circle cx='58' cy='{:.2}' r='11' stroke-width='6.5' transform='rotate({angle:.2} 58 58)'/></g>{shade}",
                ring + 13.0,
                0.12 + 0.2 * pulse,
                69.0 - ring
            )
        }
    };
    format!("<g transform='translate({x:.2} 0)'>{content}<circle cx='58' cy='58' r='54.5' fill='none' stroke='#2a2c35'/></g>")
}

fn run(inbox: Receiver<ToModule>, outbox: Outbox) {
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
    Player::new(mail, outbox).run(&all);
}

struct Player {
    mail: Sender<Mail>,
    outbox: Outbox,
    /// The keys on the screen with the record. All show the same one.
    keys: BTreeSet<Instance>,
    likes: Likes,
    /// Only runs while a key is on the screen.
    watch: Option<Watch>,
    disc: Disc,
    track: Option<Track>,
    /// The tracks before, to see that the user goes back.
    history: VecDeque<String>,
    /// The new track goes back, and its picture is not there yet.
    waiting: Option<(String, bool)>,
    /// The picture of the last track, for another track of the same album.
    loaded: Option<(String, Art)>,
    trust_tap: Option<Instant>,
    /// Before the first answer nothing rolls in.
    fresh: bool,
}

impl Player {
    fn new(mail: Sender<Mail>, outbox: Outbox) -> Self {
        let answers = mail.clone();
        let answer = move |a| answers.send(Mail::Like(a)).is_ok();
        Self {
            mail,
            likes: Likes::new(outbox.clone(), answer),
            outbox,
            keys: BTreeSet::new(),
            watch: None,
            disc: Disc::new(Instant::now()),
            track: None,
            history: VecDeque::new(),
            waiting: None,
            loaded: None,
            trust_tap: None,
            fresh: true,
        }
    }

    fn run(mut self, all: &Receiver<Mail>) {
        loop {
            let draws =
                !self.keys.is_empty() && self.disc.turning.is_none() && !self.disc.is_steady();
            let mail = if draws {
                let next = self.disc.last + FRAME;
                all.recv_timeout(next.saturating_duration_since(Instant::now()))
            } else {
                all.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let now = Instant::now();
            match mail {
                Ok(Mail::Engine(message)) => self.message(message, now),
                Ok(Mail::Track(track)) => {
                    self.likes.track(track.as_ref(), now);
                    self.track(track, now);
                }
                Ok(Mail::Like(answer)) => self.likes.answer(answer, now),
                Ok(Mail::Art(url, bytes)) => self.art(url, bytes, now),
                Err(RecvTimeoutError::Timeout) => {
                    self.disc.step(now);
                    self.show(now);
                }
                Ok(Mail::End) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn show(&mut self, now: Instant) {
        if self.keys.is_empty() {
            return;
        }
        let picture = self.disc.picture(now);
        for &instance in &self.keys {
            let picture = picture.clone();
            self.outbox
                .send(FromModule::SetPicture { instance, picture });
        }
    }

    /// Lets the engine draw the full turn while the record still speeds up or rolls in.
    fn prepare(&self, art: &Art) {
        if self.disc.playing && *art != Art::None {
            for &instance in &self.keys {
                let picture = turn(art, 0);
                self.outbox.send(FromModule::Prepare { instance, picture });
            }
        }
    }

    fn message(&mut self, message: ToModule, now: Instant) {
        match message {
            ToModule::Appeared {
                instance,
                key_type,
                settings,
                ..
            } => {
                if self.watch.is_none() {
                    let mail = self.mail.clone();
                    self.watch = Some(Watch::start(move |t| mail.send(Mail::Track(t)).is_ok()));
                }
                if key_type == "like" {
                    let id = settings.get("client_id").and_then(Value::as_str);
                    self.likes.appeared(instance, id.unwrap_or_default());
                    return;
                }
                self.keys.insert(instance);
                // Nobody saw what happened before, so it does not move to its new state.
                self.disc.take(now);
                self.disc.settle();
                self.show(now);
            }
            ToModule::Disappeared { instance } => {
                self.keys.remove(&instance);
                self.likes.disappeared(instance);
                if self.keys.is_empty() {
                    self.fresh = true;
                    if self.likes.is_empty() {
                        self.watch = None;
                    }
                }
            }
            ToModule::Gesture {
                instance,
                gesture: Gesture::Tap,
                action: None,
            } if self.likes.has(instance) => self.likes.tap(),
            ToModule::Gesture {
                gesture, action, ..
            } => {
                if let Some(action) = wanted(gesture, action.as_ref()) {
                    if action == Action::PlayPause && self.track.is_some() {
                        // The record reacts at once. The next answers say if it is true.
                        self.trust_tap = Some(now + TRUST_TAP);
                        self.set_playing(!self.disc.playing, now);
                    }
                    if action != Action::PlayPause {
                        skipped(action == Action::Previous);
                    }
                    std::thread::spawn(move || spotify::act(action));
                }
            }
            // The state of Spotify is only known while a key is on the screen.
            ToModule::Exists { .. } => {}
            ToModule::Down { instance } => self.likes.pushed(instance, true),
            ToModule::Up { instance } => self.likes.pushed(instance, false),
        }
    }

    fn set_playing(&mut self, playing: bool, now: Instant) {
        if playing != self.disc.playing {
            self.disc.take(now);
            self.disc.playing = playing;
            if self.fresh {
                self.disc.settle();
                self.show(now);
            } else {
                self.prepare(&self.disc.art);
            }
        }
    }

    fn track(&mut self, track: Option<Track>, now: Instant) {
        if self.trust_tap.is_none_or(|t| t <= now) {
            self.trust_tap = None;
            self.set_playing(track.as_ref().is_some_and(|t| t.playing), now);
        }
        let id = |t: &Option<Track>| t.as_ref().map(|t| t.id.clone());
        let is_new = id(&track) != id(&self.track);
        self.track = track;
        if !is_new {
            // The first answer after the key appeared is over.
            self.fresh &= self.waiting.is_some();
            return;
        }
        let skip = *SKIPPED.lock().unwrap();
        let back = self.goes_back(
            skip.filter(|(_, at)| *at + SKIP > now)
                .map(|(back, _)| back),
        );
        self.waiting = None;
        match &self.track {
            None => self.swap(Art::None, back, now),
            Some(t) if t.dj => self.swap(Art::Dj, back, now),
            Some(t) => match (&t.artwork, &self.loaded) {
                (None, _) => self.swap(Art::None, back, now),
                (Some(url), Some((loaded, art))) if url == loaded => {
                    let art = art.clone();
                    self.swap(art, back, now);
                }
                (Some(url), _) => {
                    let (url, mail) = (url.clone(), self.mail.clone());
                    self.waiting = Some((url.clone(), back));
                    std::thread::spawn(move || {
                        let small = |bytes| draw::shrink(bytes, ART_SIZE);
                        let bytes = spotify::artwork(&url).map(small);
                        let _ = mail.send(Mail::Art(url, bytes));
                    });
                }
            },
        }
    }

    /// Adds the track to the history. A skip says the direction, because the track before can be
    /// one that this module never saw. Without a skip, the track before the last one means back.
    fn goes_back(&mut self, skip: Option<bool>) -> bool {
        let Some(track) = self.track.as_ref().filter(|t| !t.dj) else {
            return false;
        };
        let back = skip.unwrap_or(self.history.iter().rev().nth(1) == Some(&track.id));
        if back {
            self.history.pop_back();
        }
        if self.history.back() != Some(&track.id) {
            self.history.push_back(track.id.clone());
        }
        if self.history.len() > HISTORY {
            self.history.pop_front();
        }
        back
    }

    fn art(&mut self, url: String, bytes: Option<Vec<u8>>, now: Instant) {
        // A newer track can be there already.
        let Some((_, back)) = self.waiting.take_if(|(waiting, _)| *waiting == url) else {
            return;
        };
        let art = match bytes {
            Some(bytes) => Art::Picture(bytes.into()),
            None => {
                log::warn!("cannot load the album picture");
                Art::None
            }
        };
        if art != Art::None {
            self.loaded = Some((url, art.clone()));
        }
        self.swap(art, back, now);
    }

    fn swap(&mut self, art: Art, back: bool, now: Instant) {
        if !self.fresh {
            self.prepare(&art);
        }
        self.disc.swap(art, back, now);
        if self.fresh {
            self.disc.settle();
        }
        self.show(now);
    }
}

fn wanted(gesture: Gesture, action: Option<&Value>) -> Option<Action> {
    let Some(action) = action else {
        return (gesture == Gesture::Tap).then_some(Action::PlayPause);
    };
    match action.as_str() {
        Some("play_pause") => Some(Action::PlayPause),
        Some("next") => Some(Action::Next),
        Some("previous") => Some(Action::Previous),
        _ => {
            log::warn!("there is no Spotify action {action}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keydeck_device::{fake::FakeSurface, Surface};
    use keydeck_render::Renderer;

    fn after(t: Instant, seconds: f64) -> Instant {
        t + Duration::from_secs_f64(seconds)
    }

    /// Lets the module draw until the record is steady, and gives the number of frames.
    fn settle(disc: &mut Disc, mut now: Instant) -> (u32, Instant) {
        let mut frames = 0;
        while !disc.is_steady() {
            now += FRAME;
            disc.step(now);
            frames += 1;
            assert!(frames < 200);
        }
        (frames, now)
    }

    fn art() -> Art {
        let image = image::RgbImage::from_fn(64, 64, |x, y| {
            image::Rgb([x as u8 * 4, y as u8 * 4, if x > 32 { 200 } else { 30 }])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        Art::Picture(png.into_inner().into())
    }

    #[test]
    fn the_record_speeds_up_turns_and_stops_at_the_right_angle() {
        let start = Instant::now();
        let mut disc = Disc::new(start);
        disc.art = art();
        disc.playing = true;
        let (frames, now) = settle(&mut disc, start);
        assert!((25..60).contains(&frames), "{frames}");
        let Source::Animation {
            frames, restart, ..
        } = disc.picture(now)
        else {
            panic!("a steady record is an animation");
        };
        assert!(restart && frames.len() == STEPS as usize);

        let angle = disc.angle;
        disc.take(after(now, 0.75 * 0.034 * f64::from(STEPS)));
        let turned = (disc.angle - angle).rem_euclid(360.0);
        assert!((turned - 270.0).abs() < 0.1, "{turned}");
        disc.playing = false;
        settle(&mut disc, now);
        assert_eq!(disc.speed, 0.0);
        assert!(matches!(disc.picture(now), Source::Still(_)));
    }

    #[test]
    fn a_record_without_a_picture_does_not_turn() {
        let mut disc = Disc::new(Instant::now());
        disc.playing = true;
        assert!(disc.is_steady());
    }

    #[test]
    fn the_track_before_the_last_one_means_back() {
        let (mail, _all) = channel();
        let mut player = Player::new(mail, Outbox::for_test().0);
        let mut play = |id: &str, skip| {
            player.track = Some(Track {
                playing: true,
                id: id.into(),
                artwork: None,
                dj: false,
            });
            player.goes_back(skip)
        };
        let back = ["a", "b", "c", "b", "a", "d"].map(|id| play(id, None));
        assert_eq!(back, [false, false, false, true, true, false]);
        // Back past the first track that it saw, and forward again.
        let back = ["a", "z", "y"].map(|id| play(id, Some(true)));
        assert_eq!(back, [true; 3]);
        assert!(!play("z", Some(false)));
        assert!(play("y", None));
    }

    #[test]
    fn a_roll_goes_to_its_end_before_the_next_one() {
        let now = Instant::now();
        let mut disc = Disc::new(now);
        disc.swap(art(), false, now);
        disc.swap(Art::None, false, now);
        disc.swap(Art::Dj, true, after(now, 0.1));
        assert!(disc.art == art() && disc.change.as_ref().is_some_and(|c| c.begin == now));
        disc.step(after(now, 0.71));
        assert!(disc.art == Art::Dj && disc.change.as_ref().is_some_and(|c| c.back));
        // Back to the record that rolls in already.
        disc.swap(Art::None, false, after(now, 0.8));
        disc.swap(Art::Dj, false, after(now, 0.9));
        settle(&mut disc, after(now, 0.9));
        assert!(disc.art == Art::Dj && disc.next.is_none());
    }

    /// Also saves the pictures in `target/spotify.png`, to look at them.
    #[test]
    fn the_pictures_are_small_and_correct() {
        let now = Instant::now();
        let (surface, keypad) = FakeSurface::mx_keypad();
        let mut renderer = Renderer::new();
        let mut show = |key: u8, disc: &mut Disc, now: Instant| {
            let out = renderer.render(&disc.picture(now), 118, 118).unwrap();
            for (picture, _) in &out.frames {
                assert!(picture.jpeg().len() < 7_500, "{}", picture.jpeg().len());
            }
            surface.show(key, out.frames[0].0.clone()).unwrap();
        };
        let mut disc = Disc::new(now);
        show(0, &mut disc, now);
        disc.art = art();
        disc.angle = 30.0;
        show(1, &mut disc, now);
        (disc.playing, disc.speed) = (true, 1.0);
        show(2, &mut disc, now);
        disc.swap(Art::Dj, false, now);
        for key in 3..6 {
            show(key, &mut disc, after(now, 0.2 * f64::from(key - 2)));
        }
        disc.swap(art(), true, now);
        show(6, &mut disc, after(now, 0.3));
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/spotify.png");
        keypad.save_png(file).unwrap();
    }
}
