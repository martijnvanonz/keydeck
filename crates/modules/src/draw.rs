//! The look that all keys share: fine lines on dark metal.

use base64::{engine::general_purpose::STANDARD, Engine};
use image::imageops::FilterType;
use keydeck_render::Source;

pub const START: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='#000'/>";
/// A tile with SVG content on it, for a key that belongs to the projects. `lit` is for a key
/// that is down.
pub fn tile(colour: &str, content: &str, lit: bool) -> Source {
    let light = if lit { 0.25 } else { 0.0 };
    let tile = "x='7' y='7' width='102' height='102' rx='15'";
    Source::svg(format!(
        "{START}<rect {tile} fill='{}'/>{content}<rect {tile} fill='#fff' fill-opacity='{light}'/></svg>",
        escape(colour)
    ))
}

/// The colours of a line: light falls on it from the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Silver,
    /// For something less bright.
    Soft,
    /// For something that is not there.
    Dim,
    Green,
    Red,
}

impl Paint {
    fn colours(self) -> (&'static str, &'static str) {
        match self {
            Paint::Silver => ("#ffffff", "#8d93a3"),
            Paint::Soft => ("#d9dce4", "#7b8090"),
            Paint::Dim => ("#5a5e6b", "#3b3e48"),
            Paint::Green => ("#5cf59a", "#17a34f"),
            Paint::Red => ("#ff8a80", "#d8372c"),
        }
    }
}

/// Content on a face of dark metal, with a fine light on its edge. `down` is for a key that is
/// down.
pub fn key(content: &str, down: bool) -> Source {
    let (top, bottom, small) = if down {
        (
            "#121317",
            "#1a1c21",
            "transform='translate(4.6 4.6) scale(0.92)'",
        )
    } else {
        ("#1d1f25", "#0c0d10", "")
    };
    Source::svg(format!(
        "{START}<defs><linearGradient id='face' x1='0' y1='0' x2='0' y2='1'><stop offset='0' stop-color='{top}'/><stop offset='1' stop-color='{bottom}'/></linearGradient>\
         <linearGradient id='edge' x1='0' y1='0' x2='0' y2='1'><stop offset='0' stop-color='#fff' stop-opacity='0.16'/><stop offset='0.5' stop-color='#fff' stop-opacity='0.03'/></linearGradient></defs>\
         <rect width='116' height='116' fill='url(#face)'/><rect x='1' y='1' width='114' height='114' rx='12' fill='none' stroke='url(#edge)' stroke-width='1.5'/>\
         <g {small}>{content}</g></svg>"
    ))
}

/// Text at the bottom of the key. A long text gets smaller letters.
pub fn label(text: &str) -> String {
    let size = (165.0 / text.chars().count().max(1) as f64).clamp(8.5, 11.5);
    format!(
        "<text x='58' y='97' text-anchor='middle' font-family='Helvetica Neue' font-weight='500' font-size='{size:.1}' letter-spacing='0.4' fill='#a4aab8'>{}</text>",
        escape(text)
    )
}

/// An icon with one colour (`currentColor`), around the middle (58, `y`). Its lines are always as
/// thick as `line` units of the key, also in a small icon.
pub fn icon(svg: &str, paint: Paint, y: f64, size: f64, line: f64) -> String {
    let inside = svg
        .split_once("<svg")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(head, rest)| Some((head, rest.rsplit_once("</svg>")?.0)));
    let Some((head, inside)) = inside else {
        return String::new();
    };
    let view = head
        .split_once("viewBox=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map_or("0 0 24 24", |(view, _)| view);
    let width = view
        .split_whitespace()
        .nth(2)
        .and_then(|w| w.parse().ok())
        .unwrap_or(24.0);
    let (top, bottom) = paint.colours();
    let id = format!("{paint:?}");
    let inside = inside
        .replace("currentColor", &format!("url(#{id})"))
        .replace(
            "stroke-width=\"1.5\"",
            &format!("stroke-width=\"{:.3}\"", line * width / size),
        );
    format!(
        "<defs><linearGradient id='{id}' gradientUnits='userSpaceOnUse' x1='{:.2}' y1='{:.2}' x2='{:.2}' y2='{:.2}'><stop offset='0' stop-color='{top}'/><stop offset='1' stop-color='{bottom}'/></linearGradient></defs>\
         <svg x='{:.2}' y='{:.2}' width='{size}' height='{size}' viewBox='{view}'>{inside}</svg>",
        width * 0.17, width * 0.08, width * 0.75, width * 0.92,
        58.0 - size / 2.0,
        y - size / 2.0
    )
}

/// An SVG or PNG or JPEG file, in a square around the middle (58, `y`).
pub fn picture(file: &[u8], y: i32, size: i32) -> String {
    let kind = if file.starts_with(b"\x89PNG") {
        "png"
    } else if file.starts_with(b"\xff\xd8") {
        "jpeg"
    } else {
        "svg+xml"
    };
    format!(
        "<image x='{}' y='{}' width='{size}' height='{size}' href='data:image/{kind};base64,{}'/>",
        58 - size / 2,
        y - size / 2,
        STANDARD.encode(file)
    )
}

/// Cuts a PNG or JPEG to a square of this size. Anything else, as an SVG, stays as it is.
pub fn shrink(bytes: Vec<u8>, size: u32) -> Vec<u8> {
    let Ok(image) = image::load_from_memory(&bytes) else {
        return bytes;
    };
    let mut png = std::io::Cursor::new(Vec::new());
    let image = image.resize_to_fill(size, size, FilterType::Lanczos3);
    match image.to_rgba8().write_to(&mut png, image::ImageFormat::Png) {
        Ok(()) => png.into_inner(),
        Err(_) => bytes,
    }
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('\'', "&apos;")
}
