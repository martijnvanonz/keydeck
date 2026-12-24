//! Keys to try the engine: `test.counter` counts what you do, `test.light` has a running light.

use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;

use keydeck_engine::gesture::Gesture;
use keydeck_engine::message::{FromModule, Instance, ToModule};
use keydeck_engine::{Outbox, StartModule};
use keydeck_render::{Frame, Source, Still};

pub const START: StartModule = StartModule {
    name: "test",
    types: &["test.counter", "test.light"],
    run,
};

struct Counter {
    colour: String,
    count: u32,
    last: String,
    down: bool,
}

fn run(inbox: Receiver<ToModule>, outbox: Outbox) {
    // It stays when the key is hidden, so the count goes on when the page comes back.
    let mut counters: BTreeMap<Instance, Counter> = BTreeMap::new();
    for message in inbox {
        let instance = match message {
            ToModule::Appeared {
                instance,
                key_type,
                settings,
                ..
            } => {
                let colour = settings.get("colour").and_then(|c| c.as_str());
                let colour = colour.unwrap_or("#3c6ee6").to_string();
                if key_type == "light" {
                    let picture = light(&colour);
                    outbox.send(FromModule::SetPicture { instance, picture });
                    continue;
                }
                counters.entry(instance).or_insert(Counter {
                    colour,
                    count: 0,
                    last: "ready".into(),
                    down: false,
                });
                instance
            }
            ToModule::Disappeared { .. } => continue,
            ToModule::Down { instance } => {
                if let Some(c) = counters.get_mut(&instance) {
                    c.down = true;
                }
                instance
            }
            ToModule::Up { instance } => {
                if let Some(c) = counters.get_mut(&instance) {
                    c.down = false;
                }
                instance
            }
            ToModule::Gesture {
                instance,
                gesture,
                action,
            } => {
                if let Some(c) = counters.get_mut(&instance) {
                    c.count += 1;
                    let name = match gesture {
                        Gesture::Tap => "tap",
                        Gesture::DoubleTap => "double",
                        Gesture::TripleTap => "triple",
                        Gesture::LongPress => "long",
                    };
                    let action = action.as_ref().and_then(|a| a.as_str());
                    c.last = action.unwrap_or(name).to_string();
                }
                instance
            }
        };
        if let Some(counter) = counters.get(&instance) {
            let picture = Source::svg(draw(counter));
            outbox.send(FromModule::SetPicture { instance, picture });
        }
    }
}

const START_SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='#08080a'/>";

fn draw(c: &Counter) -> String {
    let (colour, last) = (escape(&c.colour), escape(&c.last));
    let light = if c.down { 0.45 } else { 0.0 };
    format!(
        "{START_SVG}<rect x='7' y='7' width='102' height='102' rx='15' fill='{colour}'/>\
         <rect x='7' y='7' width='102' height='102' rx='15' fill='#fff' fill-opacity='{light}'/>\
         <g fill='#fff' font-family='Helvetica Neue' font-weight='bold' text-anchor='middle'>\
         <text x='58' y='66' font-size='44'>{}</text><text x='58' y='94' font-size='15'>{last}</text></g></svg>",
        c.count
    )
}

fn light(colour: &str) -> Source {
    const STEPS: u32 = 30;
    let colour = escape(colour);
    let ring = "x='4.5' y='4.5' width='107' height='107' rx='17.5' fill='none' stroke='#fff' stroke-width='5'";
    let tile =
        format!("{START_SVG}<rect x='11' y='11' width='94' height='94' rx='12' fill='{colour}'/>");
    let frames = (0..STEPS)
        .map(|n| Frame {
            // The ring is 398 long.
            picture: Still::Svg(format!(
                "{tile}<rect {ring} stroke-opacity='0.16'/><rect {ring} stroke-linecap='round' stroke-dasharray='95 303' stroke-dashoffset='{}'/></svg>",
                -398.0 * f64::from(n) / f64::from(STEPS)
            )),
            // Two ticks of the engine, so that each step takes the same time.
            millis: 68,
        })
        .collect();
    let calm = format!(
        "{tile}<rect {ring} stroke-opacity='0.5'/><g fill='#fff'><circle cx='40' cy='58' r='6'/><circle cx='58' cy='58' r='6'/><circle cx='76' cy='58' r='6'/></g></svg>"
    );
    Source::Animation {
        frames,
        calm: Some(Still::Svg(calm)),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('\'', "&apos;")
}
