//! `launcher.open`: opens an app, a file or a web page.
//!
//! Settings: `open` (what a tap opens), and if you want `label` and `icon` (an SVG, PNG or JPEG
//! file). An SVG with `currentColor` gets the look of the other keys. An app without an icon gets
//! its own, and `zoom` makes that larger, for example 1.2 to hide its edge. An action of a gesture
//! is also something to open.

use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_platform::open;
use keydeck_render::Source;
use serde_json::{Map, Value};

use crate::draw::{self, Paint};

pub const START: StartModule = StartModule {
    name: "launcher",
    types: &["launcher.open"],
    run,
};

/// An app icon has an empty edge. At this size its picture fills the key.
const APP: i32 = 132;

struct Key {
    open: Option<String>,
    normal: Source,
    lit: Source,
}

fn run(inbox: Receiver<ToModule>, outbox: Outbox) {
    // A key stays here when it is hidden, so its icon is read one time.
    let mut keys: BTreeMap<Instance, Key> = BTreeMap::new();
    let show = |keys: &BTreeMap<Instance, Key>, instance, lit| {
        if let Some(key) = keys.get(&instance) {
            let picture = if lit { &key.lit } else { &key.normal }.clone();
            outbox.send(FromModule::SetPicture { instance, picture });
        }
    };
    for message in inbox {
        match message {
            ToModule::Exists {
                instance, settings, ..
            }
            | ToModule::Appeared {
                instance, settings, ..
            } => {
                keys.entry(instance).or_insert_with(|| read(&settings));
                show(&keys, instance, false);
            }
            ToModule::Down { instance } => show(&keys, instance, true),
            ToModule::Up { instance } => show(&keys, instance, false),
            ToModule::Disappeared { .. } => {}
            ToModule::Gesture {
                instance,
                gesture,
                action,
            } => {
                let own = keys.get(&instance).and_then(|k| k.open.clone());
                if let Some(target) = target(gesture, action.as_ref(), own) {
                    // `open` waits for macOS. The other keys must not wait for that.
                    std::thread::spawn(move || {
                        if let Err(e) = open::open(&target) {
                            log::warn!("cannot open {target}: {e}");
                        }
                    });
                }
            }
        }
    }
}

fn target(gesture: Gesture, action: Option<&Value>, own: Option<String>) -> Option<String> {
    match action {
        Some(action) => action.as_str().map(whole),
        None if gesture == Gesture::Tap => own,
        None => None,
    }
}

fn read(settings: &Map<String, Value>) -> Key {
    let text = |name: &str| settings.get(name).and_then(Value::as_str);
    let open = text("open").map(whole);
    if open.is_none() {
        log::warn!("a launcher.open key has no \"open\" in its settings");
    }
    let file = text("icon").map(home).and_then(|path| {
        std::fs::read(&path)
            .map_err(|e| log::warn!("cannot read the icon {path}: {e}"))
            .ok()
    });
    let app = open.as_deref().filter(|o| o.ends_with(".app"));
    let label = text("label");
    let mut content = String::new();
    if let Some(file) = file {
        content += &match std::str::from_utf8(&file) {
            // It has no colour of its own, so it gets the look of the other keys.
            Ok(svg) if svg.contains("currentColor") => {
                let (y, size) = if label.is_some() {
                    (47.0, 44.0)
                } else {
                    (58.0, 54.0)
                };
                draw::icon(svg, Paint::Silver, y, size, 3.1)
            }
            _ => {
                let (y, size) = if label.is_some() { (47, 50) } else { (58, 80) };
                draw::picture(&file, y, size)
            }
        };
    } else if let Some(icon) = app.and_then(open::icon) {
        let (y, size) = if label.is_some() { (44, 78) } else { (58, APP) };
        let zoom = settings.get("zoom").and_then(Value::as_f64).unwrap_or(1.0);
        let size = (f64::from(size) * zoom.clamp(0.2, 3.0)) as i32;
        content += &draw::picture(&icon, y, size);
    }
    if let Some(label) = label {
        content += &draw::label(label);
    } else if content.is_empty() {
        // A key that does something must never look empty.
        content = draw::label(text("open").unwrap_or("no \"open\""));
    }
    Key {
        open,
        normal: draw::key(&content, false),
        lit: draw::key(&content, true),
    }
}

/// What `open` means: the name of an app is enough.
fn whole(target: &str) -> String {
    let path = home(target);
    if path.contains(['/', ':']) {
        return path;
    }
    open::find_app(&path).unwrap_or_else(|| {
        log::warn!("there is no app {path}");
        path
    })
}

/// `~/` is the home folder.
fn home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tap_opens_the_target_and_other_gestures_need_an_action() {
        let own = || Some("own".to_string());
        assert_eq!(target(Gesture::Tap, None, own()), own());
        assert_eq!(target(Gesture::LongPress, None, own()), None);
        let action = json!("https://example.com");
        let expected = Some("https://example.com".to_string());
        assert_eq!(target(Gesture::LongPress, Some(&action), own()), expected);
    }
}
