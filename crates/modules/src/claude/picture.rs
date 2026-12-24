//! The pictures of the Claude page. The project fills the key. A black track runs along the edge,
//! and the status is a light in that track, so it never touches the colour of the project.

use keydeck_render::{Frame, Source, Still};

use super::projects::Look;
use super::sessions::State;
use crate::draw::{self, escape, START};

const BLACK: [u8; 3] = [12, 13, 16];
const WHITE: [u8; 3] = [255; 3];
/// The track is 400 long.
const TRACK: &str = "x='4.5' y='4.5' width='107' height='107' rx='17.5' fill='none'";
const TILE: &str = "x='7' y='7' width='102' height='102' rx='15'";
/// Two ticks of the engine, so that each step takes the same time.
const STEP: u32 = 68;

/// What a session key shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub look: Look,
    pub state: State,
    pub subagents: u32,
    /// Shells and monitors that run.
    pub others: u32,
}

pub fn empty() -> Source {
    Source::svg(format!(
        "{START}<rect x='9' y='9' width='98' height='98' rx='14' fill='#131419' stroke='#2a2c35' stroke-width='2'/></svg>"
    ))
}

pub fn session(view: &View) -> Source {
    // Each function gets the place in the loop, from 0 to 1. None is the still picture.
    let still = |at: Option<f64>| Still::Svg(draw_session(view, at));
    let steps = match view.state {
        State::Working => 32,
        State::Waiting => 16,
        State::Background => 59,
        State::Done | State::Error | State::Idle => return Source::Still(still(None)),
    };
    let frame = |n| Frame {
        picture: still(Some(f64::from(n) / f64::from(steps))),
        millis: STEP,
    };
    Source::Animation {
        frames: (0..steps).map(frame).collect(),
        calm: Some(still(None)),
        restart: false,
    }
}

fn draw_session(view: &View, at: Option<f64>) -> String {
    let look = &view.look;
    let idle = view.state == State::Idle;
    let (top, bottom) = if idle {
        (
            blend(look.colour, BLACK, 0.6),
            blend(look.colour, BLACK, 0.72),
        )
    } else {
        (
            blend(look.colour, WHITE, 0.2),
            blend(look.colour, BLACK, 0.22),
        )
    };
    let mut svg = format!("{START}{}", tile(top, bottom));
    match &look.icon {
        Some(icon) => {
            svg += &draw::picture(icon, 58, 102);
            if idle {
                svg +=
                    "<rect x='7' y='7' width='102' height='102' fill='#000' fill-opacity='0.5'/>";
            }
        }
        None => svg += &big_letters(&look.letters, 75, 48, if idle { "#8b8d99" } else { "#fff" }),
    }
    let pulse = at.map_or(0.6, |at| ((at * std::f64::consts::TAU).sin() + 1.0) / 2.0);
    if view.state == State::Waiting {
        svg += &format!(
            "<rect {TILE} fill='#ffb020' fill-opacity='{:.2}'/>",
            pulse * 0.3
        );
    }
    svg += &format!("<rect {TRACK} stroke='#000' stroke-width='9'/>");
    let ring = |colour: &str, opacity: f64| {
        format!("<rect {TRACK} stroke='{colour}' stroke-opacity='{opacity:.2}' stroke-width='5'/>")
    };
    let light = |colour: &str, dash: &str, move_by: f64| {
        format!("<rect {TRACK} stroke='{colour}' stroke-width='5' stroke-linecap='round' stroke-dasharray='{dash}' stroke-dashoffset='{:.1}'/>", -move_by)
    };
    match (view.state, at) {
        (State::Idle, _) => {}
        (State::Working, Some(at)) => {
            svg += &ring("#fff", 0.16);
            svg += &light("#fff", "95 305", at * 400.0);
        }
        (State::Working, None) => {
            svg += &ring("#fff", 0.5);
            svg += &badge(91, "#fff");
            svg += "<g fill='#12131a'><circle cx='85' cy='25' r='2.4'/><circle cx='91' cy='25' r='2.4'/><circle cx='97' cy='25' r='2.4'/></g>";
        }
        (State::Waiting, _) => {
            svg += &ring("#ffb020", 0.4 + pulse * 0.6);
            svg += &badge(91, "#ffb020");
            svg += "<rect x='88.8' y='16.5' width='4.4' height='10.5' rx='2.2' fill='#1a1200'/><circle cx='91' cy='31.6' r='2.4' fill='#1a1200'/>";
        }
        (State::Background, at) => {
            svg += &ring("#af5fff", if at.is_some() { 0.22 } else { 0.7 });
            // The dashes repeat each 200, so half a turn is a full loop.
            if let Some(at) = at {
                svg += &light("#af5fff", "70 130", at * 200.0);
            }
            svg += &count(91, view.subagents, "#af5fff", "#1b0630");
        }
        (State::Done, _) => {
            svg += &ring("#3ddc68", 1.0);
            svg += &badge(91, "#3ddc68");
            svg += "<path d='M84.8 25.5 l4.4 4.4 l7.8 -9' fill='none' stroke='#06260f' stroke-width='3.4' stroke-linecap='round' stroke-linejoin='round'/>";
        }
        (State::Error, _) => {
            svg += &ring("#ff5347", 1.0);
            svg += &badge(91, "#ff5347");
            svg += "<path d='M86 20 l10 10 M96 20 l-10 10' fill='none' stroke='#2b0906' stroke-width='3.4' stroke-linecap='round'/>";
        }
    }
    if matches!(view.state, State::Background | State::Done) && view.others > 0 {
        svg += &count(25, view.others, "#3ec6e0", "#04232a");
    }
    svg + "</svg>"
}

/// A project in the list of the plus key.
pub fn project(look: &Look, lit: bool) -> Source {
    draw_project(look, "", lit)
}

/// A project with the number of its open pull requests.
pub fn pulls(look: &Look, open: u32, lit: bool) -> Source {
    let number = if open > 0 {
        count(91, open, "#3ddc68", "#06260f")
    } else {
        String::new()
    };
    draw_project(look, &number, lit)
}

fn draw_project(look: &Look, on_top: &str, lit: bool) -> Source {
    let name: String = if look.name.chars().count() > 13 {
        look.name.chars().take(12).chain(['…']).collect()
    } else {
        look.name.clone()
    };
    let icon = match &look.icon {
        Some(icon) => draw::picture(icon, 43, 54),
        None => big_letters(&look.letters, 62, 42, "#fff"),
    };
    let light = if lit { 0.25 } else { 0.0 };
    Source::svg(format!(
        "{START}{}<rect x='7' y='82' width='102' height='27' fill='{}'/>{icon}{}<rect {TILE} fill='#fff' fill-opacity='{light}'/><rect {TRACK} stroke='#000' stroke-width='9'/>{on_top}</svg>",
        tile(blend(look.colour, WHITE, 0.2), blend(look.colour, BLACK, 0.22)),
        hex(blend(look.colour, BLACK, 0.55)),
        big_letters(&name, 100, if name.chars().count() > 11 { 11 } else { 13 }, "#fff"),
    ))
}

pub fn plus(lit: bool) -> Source {
    let content = format!("<rect {TILE} fill='none' stroke='#3a3d49' stroke-width='2.5' stroke-dasharray='7 7' stroke-linecap='round'/><path d='M58 38 v40 M38 58 h40' fill='none' stroke='#e9eaee' stroke-width='7' stroke-linecap='round'/>");
    draw::tile("#17181e", &content, lit)
}

fn tile(top: [u8; 3], bottom: [u8; 3]) -> String {
    format!(
        "<defs><linearGradient id='tile' x1='0' y1='0' x2='0' y2='1'><stop offset='0' stop-color='{}'/><stop offset='1' stop-color='{}'/></linearGradient></defs><rect {TILE} fill='url(#tile)'/>",
        hex(top),
        hex(bottom)
    )
}

fn big_letters(text: &str, y: u32, size: u32, colour: &str) -> String {
    format!("<text x='58' y='{y}' text-anchor='middle' font-family='Helvetica Neue' font-weight='bold' font-size='{size}' fill='{colour}'>{}</text>", escape(text))
}

fn badge(x: u32, colour: &str) -> String {
    format!("<circle cx='{x}' cy='25' r='17' fill='#000'/><circle cx='{x}' cy='25' r='13.5' fill='{colour}'/>")
}

fn count(x: u32, number: u32, colour: &str, text_colour: &str) -> String {
    let (text, y, size) = if number > 9 {
        ("9+".to_string(), 29.5, 12)
    } else {
        (number.max(1).to_string(), 31.0, 17)
    };
    format!("{}<text x='{x}' y='{y}' text-anchor='middle' font-family='Helvetica Neue' font-weight='bold' font-size='{size}' fill='{text_colour}'>{text}</text>", badge(x, colour))
}

fn blend(a: [u8; 3], b: [u8; 3], amount: f64) -> [u8; 3] {
    [0, 1, 2].map(|i| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * amount) as u8)
}

pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use keydeck_device::{fake::FakeSurface, Surface};
    use keydeck_render::Renderer;

    fn view(state: State, letters: &str) -> View {
        let look = Look {
            name: "My project".into(),
            letters: letters.into(),
            colour: [0x0f, 0x76, 0x6e],
            icon: None,
        };
        View {
            look,
            state,
            subagents: 2,
            others: 12,
        }
    }

    /// Also saves all pictures in `target/claude-page.png`, to look at them.
    #[test]
    fn all_pictures_are_correct_and_small_enough() {
        let all = [
            session(&view(State::Working, "WO")),
            session(&view(State::Waiting, "WA")),
            session(&view(State::Background, "BG")),
            session(&view(State::Done, "DO")),
            session(&view(State::Error, "ER")),
            session(&view(State::Idle, "ID")),
            empty(),
            project(&view(State::Idle, "<&").look, false),
            plus(true),
        ];
        let (surface, keypad) = FakeSurface::mx_keypad();
        let mut renderer = Renderer::new();
        for (key, source) in all.iter().enumerate() {
            let out = renderer.render(source, 118, 118).unwrap();
            for (picture, _) in &out.frames {
                assert!(picture.jpeg().len() < 6_800, "key {key}");
            }
            assert_eq!(out.calm.is_some(), key < 3);
            surface.show(key as u8, out.frames[0].0.clone()).unwrap();
        }
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/claude-page.png");
        keypad.save_png(file).unwrap();
    }
}
