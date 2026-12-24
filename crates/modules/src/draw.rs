//! The look that all keys share: large icons on black.

use std::collections::BTreeMap;
use std::sync::Mutex;

use base64::{engine::general_purpose::STANDARD, Engine};
use image::imageops::FilterType;
use keydeck_platform::symbol::{self, Symbol};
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

/// Content on black, without a tile: the key itself is the frame. It gets smaller while the key
/// is down.
pub fn key(content: &str, down: bool) -> Source {
    let small = if down {
        "transform='translate(7 7) scale(0.88)' opacity='0.7'"
    } else {
        ""
    };
    Source::svg(format!("{START}<g {small}>{content}</g></svg>"))
}

/// Text at the bottom of the key. A long text gets smaller letters.
pub fn label(text: &str) -> String {
    let size = (186.0 / text.chars().count().max(1) as f64).clamp(9.0, 14.0);
    format!(
        "<text x='58' y='102' text-anchor='middle' font-family='Helvetica Neue' font-weight='500' font-size='{size:.1}' fill='#d3d5de'>{}</text>",
        escape(text)
    )
}

/// An icon of macOS around the middle (58, `y`). `size` is as the size of letters.
pub fn symbol(name: &str, colour: &str, y: f64, size: f64) -> String {
    static KNOWN: Mutex<BTreeMap<(String, String), Option<Symbol>>> = Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap();
    let symbol = known
        .entry((name.into(), colour.into()))
        .or_insert_with(|| {
            let symbol = symbol::symbol(name, colour);
            if symbol.is_none() {
                log::warn!("macOS has no symbol \"{name}\"");
            }
            symbol
        });
    let Some(symbol) = symbol else {
        return String::new();
    };
    let (width, height) = (symbol.width * size, symbol.height * size);
    format!(
        "<image x='{:.2}' y='{:.2}' width='{width:.2}' height='{height:.2}' href='data:image/png;base64,{}'/>",
        58.0 - width / 2.0,
        y - height / 2.0,
        STANDARD.encode(&symbol.png)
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
