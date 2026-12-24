//! Makes the JPEG pictures for the keys. The same source and size are drawn one time.

mod source;

pub use source::{Frame, Source, Still};

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use anyhow::Context;
use image::imageops::FilterType;
use keydeck_device::Picture;
use resvg::{tiny_skia, usvg};

/// Nine pictures of this size fit in one update of the keypad.
const GOOD_SIZE: usize = 6_800;
/// The first quality that gives a picture below `GOOD_SIZE` is used, or else the last.
const QUALITIES: [u8; 3] = [90, 80, 70];
/// When the cache holds more bytes, the pictures that were not used for the longest time go.
const CACHE_BYTES: usize = 32 * 1024 * 1024;

/// A source that is ready for the keypad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// At least one. More than one is an animation.
    pub frames: Vec<(Picture, Duration)>,
    pub calm: Option<Picture>,
    pub restart: bool,
}

struct Cached {
    picture: Picture,
    used: u64,
}

pub struct Renderer {
    options: usvg::Options,
    fonts: usvg::FontdbResolver,
    cache: HashMap<u64, Cached>,
    bytes: usize,
    limit: usize,
    /// Counts the uses, to know the oldest.
    uses: u64,
    drawn: u64,
}

impl Renderer {
    /// The first text loads the fonts of the system, so make one renderer and keep it.
    pub fn new() -> Self {
        Self {
            options: usvg::Options {
                font_family: "Helvetica Neue".into(),
                ..Default::default()
            },
            fonts: usvg::FontdbResolver::system(),
            cache: HashMap::new(),
            bytes: 0,
            limit: CACHE_BYTES,
            uses: 0,
            drawn: 0,
        }
    }

    pub fn render(&mut self, source: &Source, width: u16, height: u16) -> anyhow::Result<Rendered> {
        match source {
            Source::Still(still) => Ok(Rendered {
                frames: vec![(self.still(still, width, height)?, Duration::ZERO)],
                calm: None,
                restart: false,
            }),
            Source::Animation {
                frames,
                calm,
                restart,
            } => {
                anyhow::ensure!(!frames.is_empty(), "an animation without frames");
                Ok(Rendered {
                    frames: frames
                        .iter()
                        .map(|f| {
                            let picture = self.still(&f.picture, width, height)?;
                            Ok((picture, Duration::from_millis(f.millis.max(1).into())))
                        })
                        .collect::<anyhow::Result<_>>()?,
                    calm: calm
                        .as_ref()
                        .map(|c| self.still(c, width, height))
                        .transpose()?,
                    restart: *restart,
                })
            }
        }
    }

    /// Draws a picture that a later `render` needs.
    pub fn prepare(&mut self, still: &Still, width: u16, height: u16) -> anyhow::Result<()> {
        self.still(still, width, height).map(drop)
    }

    /// How many pictures were really drawn, and did not come from the cache.
    pub fn drawn(&self) -> u64 {
        self.drawn
    }

    fn still(&mut self, still: &Still, width: u16, height: u16) -> anyhow::Result<Picture> {
        let mut hasher = DefaultHasher::new();
        (still, width, height).hash(&mut hasher);
        let key = hasher.finish();
        self.uses += 1;
        if let Some(cached) = self.cache.get_mut(&key) {
            cached.used = self.uses;
            return Ok(cached.picture.clone());
        }
        let rgb = match still {
            Still::Svg(text) => self.draw_svg(text, width, height)?,
            Still::Image(bytes) => draw_image(bytes, width, height)?,
        };
        let picture = encode(width, height, &rgb)?;
        self.drawn += 1;
        self.bytes += picture.jpeg().len();
        self.cache.insert(
            key,
            Cached {
                picture: picture.clone(),
                used: self.uses,
            },
        );
        if self.bytes > self.limit {
            self.make_room();
        }
        Ok(picture)
    }

    /// Goes down to three quarters of the limit, so that this does not run for each new picture.
    fn make_room(&mut self) {
        let mut oldest: Vec<(u64, u64)> = self.cache.iter().map(|(k, c)| (c.used, *k)).collect();
        oldest.sort_unstable();
        for (_, key) in oldest {
            if self.bytes <= self.limit / 4 * 3 {
                break;
            }
            if let Some(cached) = self.cache.remove(&key) {
                self.bytes -= cached.picture.jpeg().len();
            }
        }
    }

    fn draw_svg(&self, text: &str, width: u16, height: u16) -> anyhow::Result<Vec<u8>> {
        let resolvers = usvg::Resolvers {
            font: &self.fonts,
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(text, &self.options, &resolvers)
            .context("the SVG is not correct")?;
        let mut pixmap =
            tiny_skia::Pixmap::new(width.into(), height.into()).context("a key without size")?;
        pixmap.fill(tiny_skia::Color::BLACK);
        let scale = tiny_skia::Transform::from_scale(
            f32::from(width) / tree.size().width(),
            f32::from(height) / tree.size().height(),
        );
        resvg::render(&tree, scale, &mut pixmap.as_mut());
        // The background is solid, so the pixels need no correction for transparency.
        Ok(pixmap
            .data()
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect())
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

fn draw_image(bytes: &[u8], width: u16, height: u16) -> anyhow::Result<Vec<u8>> {
    let image = image::load_from_memory(bytes)
        .context("the image is not a correct PNG or JPEG")?
        .resize_to_fill(width.into(), height.into(), FilterType::Lanczos3)
        .to_rgba8();
    // Transparent parts become black.
    Ok(image
        .pixels()
        .flat_map(|p| {
            let [r, g, b, a] = p.0;
            [r, g, b].map(|c| (u16::from(c) * u16::from(a) / 255) as u8)
        })
        .collect())
}

fn encode(width: u16, height: u16, rgb: &[u8]) -> anyhow::Result<Picture> {
    let mut picture = Picture::from_rgb(width, height, rgb, QUALITIES[0])?;
    for quality in &QUALITIES[1..] {
        if picture.jpeg().len() <= GOOD_SIZE {
            break;
        }
        picture = Picture::from_rgb(width, height, rgb, *quality)?;
    }
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(colour: &str) -> Still {
        Still::Svg(format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='{colour}'/></svg>"
        ))
    }

    fn pixels(picture: &Picture) -> image::RgbImage {
        image::load_from_memory(picture.jpeg()).unwrap().to_rgb8()
    }

    #[test]
    fn an_svg_fills_the_key() {
        let source = Source::Still(square("#ff0000"));
        let out = Renderer::new().render(&source, 118, 118).unwrap();
        let picture = pixels(&out.frames[0].0);
        assert_eq!(picture.dimensions(), (118, 118));
        for at in [(1, 1), (116, 116), (59, 59)] {
            let [r, g, b] = picture.get_pixel(at.0, at.1).0;
            assert!(r > 240 && g < 15 && b < 15, "{at:?}");
        }
    }

    #[test]
    fn text_is_drawn() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><text x='58' y='75' text-anchor='middle' font-family='Helvetica Neue' font-weight='bold' font-size='48' fill='#fff'>PG</text></svg>";
        let out = Renderer::new().render(&Source::svg(svg), 118, 118).unwrap();
        let white = pixels(&out.frames[0].0)
            .pixels()
            .filter(|p| p.0[0] > 200)
            .count();
        assert!(white > 500, "{white} white pixels");
    }

    #[test]
    fn a_busy_session_key_fits_nine_times_in_one_update() {
        // The style of ClaudeDeck: a gradient, large letters, a light on the edge and a badge.
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='#08080a'/>\
            <defs><linearGradient id='t' x1='0' y1='0' x2='0' y2='1'><stop offset='0' stop-color='#e58a68'/><stop offset='1' stop-color='#b95d3f'/></linearGradient></defs>\
            <rect x='7' y='7' width='102' height='102' rx='15' fill='url(#t)'/>\
            <text x='58' y='75' text-anchor='middle' font-family='Helvetica Neue' font-weight='bold' font-size='48' fill='#fff'>PG</text>\
            <rect x='4.5' y='4.5' width='107' height='107' rx='17.5' fill='none' stroke='#af5fff' stroke-width='5' stroke-dasharray='70 130'/>\
            <circle cx='91' cy='25' r='17' fill='#08080a'/><circle cx='91' cy='25' r='13.5' fill='#ffb020'/></svg>";
        let source = Source::svg(svg);
        let out = Renderer::new().render(&source, 118, 118).unwrap();
        let size = out.frames[0].0.jpeg().len();
        println!("{size} bytes");
        assert!(size <= GOOD_SIZE, "{size} bytes");
    }

    #[test]
    fn an_image_is_cut_to_the_key_and_transparent_becomes_black() {
        let mut wide = image::RgbaImage::from_pixel(300, 100, image::Rgba([0, 0, 255, 255]));
        for y in 0..50 {
            for x in 0..300 {
                wide.put_pixel(x, y, image::Rgba([255, 255, 255, 0]));
            }
        }
        let mut png = std::io::Cursor::new(Vec::new());
        wide.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let source = Source::Still(Still::Image(png.into_inner()));
        let out = Renderer::new().render(&source, 118, 118).unwrap();
        let picture = pixels(&out.frames[0].0);
        assert_eq!(picture.dimensions(), (118, 118));
        assert!(picture.get_pixel(59, 10).0.iter().all(|c| *c < 20));
        assert!(picture.get_pixel(59, 110).0[2] > 230);
    }

    #[test]
    fn the_same_picture_is_drawn_one_time() {
        let mut renderer = Renderer::new();
        let frame = |c| Frame {
            picture: square(c),
            millis: 100,
        };
        let source = Source::Animation {
            frames: vec![frame("#f00"), frame("#0f0"), frame("#f00")],
            calm: Some(square("#0f0")),
            restart: false,
        };
        let first = renderer.render(&source, 118, 118).unwrap();
        assert_eq!(renderer.drawn(), 2);
        assert_eq!(first.calm.as_ref(), Some(&first.frames[1].0));
        assert_eq!(renderer.render(&source, 118, 118).unwrap(), first);
        assert_eq!(renderer.drawn(), 2);
        renderer.render(&source, 60, 60).unwrap();
        assert_eq!(renderer.drawn(), 4);
    }

    #[test]
    fn the_cache_forgets_the_oldest_pictures() {
        let mut renderer = Renderer::new();
        let one = |r: &mut Renderer, c: &str| {
            r.render(&Source::Still(square(c)), 118, 118).unwrap();
            r.drawn()
        };
        one(&mut renderer, "#f00");
        renderer.limit = renderer.bytes * 3;
        one(&mut renderer, "#0f0");
        one(&mut renderer, "#f00");
        for c in ["#00f", "#ff0"] {
            one(&mut renderer, c);
        }
        assert!(renderer.bytes <= renderer.limit);
        let before = renderer.drawn();
        assert_eq!(one(&mut renderer, "#ff0"), before);
        assert_eq!(one(&mut renderer, "#0f0"), before + 1);
    }

    #[test]
    fn a_wrong_source_is_an_error() {
        let mut renderer = Renderer::new();
        let empty = Source::Animation {
            frames: vec![],
            calm: None,
            restart: false,
        };
        for source in [
            Source::svg("no svg"),
            Source::Still(Still::Image(vec![1, 2, 3])),
            empty,
        ] {
            assert!(renderer.render(&source, 118, 118).is_err());
        }
    }

    #[test]
    fn a_source_survives_json() {
        let source = Source::Animation {
            frames: vec![Frame {
                picture: Still::Image(vec![0, 255, 7]),
                millis: 40,
            }],
            calm: Some(square("#f00")),
            restart: true,
        };
        let json = serde_json::to_string(&source).unwrap();
        assert!(json.contains("\"AP8H\""), "{json}");
        assert_eq!(serde_json::from_str::<Source>(&json).unwrap(), source);
    }
}
