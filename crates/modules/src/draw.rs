//! The look that all keys share: a tile with round corners, on black.

use base64::{engine::general_purpose::STANDARD, Engine};
use image::imageops::FilterType;
use keydeck_render::Source;

pub const START: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='#08080a'/>";
/// The colour of a key without its own colour.
pub const DARK: &str = "#1b1c23";

/// A tile with SVG content on it. `lit` is for a key that is down.
pub fn tile(colour: &str, content: &str, lit: bool) -> Source {
    let light = if lit { 0.25 } else { 0.0 };
    let tile = "x='7' y='7' width='102' height='102' rx='15'";
    Source::svg(format!(
        "{START}<rect {tile} fill='{}'/>{content}<rect {tile} fill='#fff' fill-opacity='{light}'/></svg>",
        escape(colour)
    ))
}

/// Text at the bottom of the tile. A long text gets smaller letters.
pub fn label(text: &str) -> String {
    let size = (170.0 / text.chars().count().max(1) as f64).clamp(9.0, 14.0);
    format!(
        "<text x='58' y='97' text-anchor='middle' font-family='Helvetica Neue' font-weight='bold' font-size='{size:.1}' fill='#fff'>{}</text>",
        escape(text)
    )
}

/// An SVG or PNG or JPEG file, in a square around the middle (58, `y`).
pub fn picture(file: &[u8], y: u32, size: u32) -> String {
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
