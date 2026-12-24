//! The media keys: sound, music and the brightness of the screens.
//!
//! Volume and brightness act when the key goes down, and go on while it is down. The other keys
//! act on a gesture. An action in the settings file is one of the names in `NAMES`.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::media::{self, MediaKey};
use keydeck_render::Source;
use serde_json::Value;

use crate::{draw, spotify};

pub const START: StartModule = StartModule {
    name: "media",
    types: &[
        "media.mute",
        "media.volume_down",
        "media.volume_up",
        "media.previous",
        "media.play_pause",
        "media.next",
        "media.brightness_down",
        "media.brightness_up",
    ],
    run: |inbox, outbox| run(&inbox, &outbox, press, media::muted),
};

fn press(key: MediaKey) -> Result<(), &'static str> {
    match key {
        MediaKey::Next => spotify::skipped(false),
        MediaKey::Previous => spotify::skipped(true),
        _ => {}
    }
    media::press(key)
}

/// The key types, and also the actions of a gesture.
const NAMES: [(&str, MediaKey); 8] = [
    ("mute", MediaKey::Mute),
    ("volume_down", MediaKey::VolumeDown),
    ("volume_up", MediaKey::VolumeUp),
    ("previous", MediaKey::Previous),
    ("play_pause", MediaKey::PlayPause),
    ("next", MediaKey::Next),
    ("brightness_down", MediaKey::BrightnessDown),
    ("brightness_up", MediaKey::BrightnessUp),
];

/// A key that is down waits this long, and then goes on with one step each `REPEAT`.
const REPEAT_AFTER: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(90);
/// How often the sound is checked while a mute key is on the screen.
const CHECK_SOUND: Duration = Duration::from_secs(1);
/// Our own push of the mute key shows sooner.
const CHECK_SOON: Duration = Duration::from_millis(100);

struct Key {
    media: MediaKey,
    down: bool,
    repeat: Option<Instant>,
}

fn run(
    inbox: &Receiver<ToModule>,
    outbox: &Outbox,
    press: impl Fn(MediaKey) -> Result<(), &'static str>,
    muted: impl Fn() -> Option<bool>,
) {
    let press = |key| {
        if let Err(e) = press(key) {
            log::warn!("cannot press {key:?}: {e}");
        }
    };
    // Only the keys on the screen.
    let mut keys: BTreeMap<Instance, Key> = BTreeMap::new();
    let mut silent = false;
    let mut check: Option<Instant> = None;
    loop {
        let next = keys.values().filter_map(|k| k.repeat).chain(check).min();
        let message = match next {
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => inbox.recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        let mut changed = Vec::new();
        match message {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(ToModule::Appeared {
                instance, key_type, ..
            }) => {
                if let Some(media) = by_name(&key_type) {
                    if media == MediaKey::Mute {
                        silent = muted() == Some(true);
                        check = Some(now + CHECK_SOUND);
                    }
                    let key = Key {
                        media,
                        down: false,
                        repeat: None,
                    };
                    keys.insert(instance, key);
                    changed.push(instance);
                }
            }
            Ok(ToModule::Disappeared { instance }) => {
                keys.remove(&instance);
                if !keys.values().any(|k| k.media == MediaKey::Mute) {
                    check = None;
                }
            }
            Ok(ToModule::Down { instance }) => {
                if let Some(key) = keys.get_mut(&instance) {
                    key.down = true;
                    if goes_on(key.media) {
                        press(key.media);
                        key.repeat = Some(now + REPEAT_AFTER);
                    }
                    changed.push(instance);
                }
            }
            Ok(ToModule::Up { instance }) => {
                if let Some(key) = keys.get_mut(&instance) {
                    key.down = false;
                    key.repeat = None;
                    changed.push(instance);
                }
            }
            Ok(ToModule::Gesture {
                instance,
                gesture,
                action,
            }) => {
                let own = keys.get(&instance).map(|k| k.media);
                if let Some(key) = own.and_then(|own| wanted(own, gesture, action.as_ref())) {
                    press(key);
                    if key == MediaKey::Mute && check.is_some() {
                        check = Some(now + CHECK_SOON);
                    }
                }
            }
        }
        for key in keys.values_mut() {
            if key.repeat.is_some_and(|t| t <= now) {
                press(key.media);
                key.repeat = Some(now + REPEAT);
            }
        }
        if check.is_some_and(|t| t <= now) {
            check = Some(now + CHECK_SOUND);
            let is = muted() == Some(true);
            if is != silent {
                silent = is;
                let mute = keys.iter().filter(|(_, k)| k.media == MediaKey::Mute);
                changed.extend(mute.map(|(i, _)| *i));
            }
        }
        for instance in changed {
            let picture = draw_key(&keys[&instance], silent);
            outbox.send(FromModule::SetPicture { instance, picture });
        }
    }
}

fn by_name(name: &str) -> Option<MediaKey> {
    NAMES.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)
}

fn goes_on(key: MediaKey) -> bool {
    use MediaKey::{BrightnessDown, BrightnessUp, VolumeDown, VolumeUp};
    matches!(key, VolumeUp | VolumeDown | BrightnessUp | BrightnessDown)
}

fn wanted(own: MediaKey, gesture: Gesture, action: Option<&Value>) -> Option<MediaKey> {
    match action {
        Some(action) => {
            let key = action.as_str().and_then(by_name);
            if key.is_none() {
                log::warn!("there is no media action {action}");
            }
            key
        }
        // These did their work already when the key went down.
        None if goes_on(own) => None,
        None => (gesture == Gesture::Tap).then_some(own),
    }
}

fn draw_key(key: &Key, silent: bool) -> Source {
    const SPEAKER: &str = "<path d='M26 49 h11 l15 -13 v44 l-15 -13 h-11 z' fill='#fff' stroke='#fff' stroke-width='4' stroke-linejoin='round'/>";
    const LINE: &str = "fill='none' stroke='#fff' stroke-width='6' stroke-linecap='round'";
    let sun = |rays: u32| {
        let rays: String = (0..8)
            .map(|n| {
                let end = 17 + rays;
                let turn = n * 45;
                format!(
                    "<path d='M39 43 v-{}' transform='rotate({turn} 39 58)' {LINE}/>",
                    end - 17
                )
            })
            .collect();
        format!("<circle cx='39' cy='58' r='9' fill='#fff'/>{rays}")
    };
    let plus = "M75 58 h18 M84 49 v18";
    let minus = "M75 58 h18";
    let content = match key.media {
        MediaKey::Mute if silent => {
            format!("{SPEAKER}<path d='M68 47 l22 22 M90 47 l-22 22' {LINE}/>")
        }
        MediaKey::Mute => {
            format!("{SPEAKER}<path d='M66 47 q8 11 0 22 M78 39 q14 19 0 38' {LINE}/>")
        }
        MediaKey::VolumeUp => format!("{SPEAKER}<path d='{plus}' {LINE}/>"),
        MediaKey::VolumeDown => format!("{SPEAKER}<path d='{minus}' {LINE}/>"),
        MediaKey::BrightnessUp => format!("{}<path d='{plus}' {LINE}/>", sun(5)),
        MediaKey::BrightnessDown => format!("{}<path d='{minus}' {LINE}/>", sun(1)),
        MediaKey::PlayPause => "<path d='M26 39 l26 19 l-26 19 z M71 39 v38 M88 39 v38' fill='#fff' stroke='#fff' stroke-width='7' stroke-linejoin='round' stroke-linecap='round'/>".into(),
        MediaKey::Next => "<path d='M36 38 l30 20 l-30 20 z M80 38 v40' fill='#fff' stroke='#fff' stroke-width='7' stroke-linejoin='round' stroke-linecap='round'/>".into(),
        MediaKey::Previous => "<path d='M80 38 l-30 20 l30 20 z M36 38 v40' fill='#fff' stroke='#fff' stroke-width='7' stroke-linejoin='round' stroke-linecap='round'/>".into(),
    };
    let red = key.media == MediaKey::Mute && silent;
    draw::tile(if red { "#b3352f" } else { draw::DARK }, &content, key.down)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc::channel;

    const I: Instance = Instance(1);

    fn appeared(key_type: &str) -> ToModule {
        ToModule::Appeared {
            instance: I,
            key_type: key_type.into(),
            settings: serde_json::Map::new(),
            width: 118,
            height: 118,
        }
    }

    /// Sends the messages with a pause after each one, and gives the keys that were pressed.
    fn play(messages: Vec<(ToModule, u64)>) -> Vec<MediaKey> {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for (message, pause) in messages {
                tx.send(message).unwrap();
                std::thread::sleep(Duration::from_millis(pause));
            }
        });
        let pressed = RefCell::new(Vec::new());
        let (outbox, _pictures) = Outbox::for_test();
        let press = |key| {
            pressed.borrow_mut().push(key);
            Ok(())
        };
        run(&rx, &outbox, press, || None);
        pressed.into_inner()
    }

    #[test]
    fn volume_acts_at_once_and_goes_on_while_the_key_is_down() {
        let (down, up) = (ToModule::Down { instance: I }, ToModule::Up { instance: I });
        let short = vec![
            (appeared("volume_up"), 0),
            (down.clone(), 50),
            (up.clone(), 0),
        ];
        assert_eq!(play(short), [MediaKey::VolumeUp]);
        let long = vec![(appeared("volume_up"), 0), (down, 700), (up, 200)];
        let count = play(long).len();
        assert!((3..=5).contains(&count), "{count} steps");
    }

    #[test]
    fn a_hidden_key_does_not_go_on() {
        let down = ToModule::Down { instance: I };
        let gone = ToModule::Disappeared { instance: I };
        let messages = vec![(appeared("volume_up"), 0), (down, 50), (gone, 600)];
        assert_eq!(play(messages).len(), 1);
    }

    #[test]
    fn a_gesture_does_its_action_or_else_the_key_itself() {
        use Gesture::{DoubleTap, Tap, TripleTap};
        let play = MediaKey::PlayPause;
        assert_eq!(wanted(play, Tap, None), Some(play));
        assert_eq!(
            wanted(play, DoubleTap, Some(&json!("next"))),
            Some(MediaKey::Next)
        );
        assert_eq!(wanted(play, TripleTap, None), None);
        assert_eq!(wanted(play, Tap, Some(&json!("dance"))), None);
        assert_eq!(wanted(MediaKey::VolumeUp, Tap, None), None);
    }

    #[test]
    fn the_mute_key_follows_the_sound() {
        let (tx, rx) = channel();
        let (outbox, pictures) = Outbox::for_test();
        tx.send(appeared("mute")).unwrap();
        let tap = ToModule::Gesture {
            instance: I,
            gesture: Gesture::Tap,
            action: None,
        };
        tx.send(tap).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(tx);
        });
        let silent = Cell::new(false);
        let press = |_| {
            silent.set(!silent.get());
            Ok(())
        };
        run(&rx, &outbox, press, || Some(silent.get()));
        drop(outbox);
        let red: Vec<bool> = pictures
            .iter()
            .map(|m| format!("{m:?}").contains("#b3352f"))
            .collect();
        assert_eq!(red, [false, true]);
    }

    #[test]
    fn each_type_has_a_name() {
        let names = START
            .types
            .iter()
            .map(|t| t.strip_prefix("media.").unwrap());
        assert!(names.map(by_name).all(|k| k.is_some()));
        assert_eq!(START.types.len(), NAMES.len());
    }
}
