//! The icons of macOS itself (SF Symbols). The app "SF Symbols" of Apple shows their names.

use objc2_app_kit::{NSColor, NSImage, NSImageSymbolConfiguration};
use objc2_foundation::{NSArray, NSString};

const POINTS: f64 = 128.0;
/// The name for it in macOS is "semibold".
const WEIGHT: f64 = 0.3;

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub png: Vec<u8>,
    /// For letters of size 1. All symbols fit together when they are drawn for the same size.
    pub width: f64,
    pub height: f64,
}

/// `colour` is as `#rrggbb`. None when macOS has no symbol with this name.
pub fn symbol(name: &str, colour: &str) -> Option<Symbol> {
    let value = u32::from_str_radix(colour.trim_start_matches('#'), 16).unwrap_or(0xff_ffff);
    let [_, r, g, b] = value.to_be_bytes().map(|c| f64::from(c) / 255.0);
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0);
    let look = NSImageSymbolConfiguration::configurationWithPointSize_weight(POINTS, WEIGHT)
        .configurationByApplyingConfiguration(
            &NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_slice(&[
                &*colour,
            ])),
        );
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        None,
    )?
    .imageWithSymbolConfiguration(&look)?;
    let size = image.size();
    // SAFETY: no rectangle means the size of the image, and there are no hints.
    let picture =
        unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    Some(Symbol {
        png: crate::open::png(&picture)?,
        width: size.width / POINTS,
        height: size.height / POINTS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_has_the_symbols() {
        let heart = symbol("heart.fill", "#1ed760").unwrap();
        assert!(heart.png.starts_with(b"\x89PNG"));
        assert!((0.8..1.6).contains(&heart.width) && (0.8..1.6).contains(&heart.height));
        assert_eq!(symbol("no.such.symbol", "#ffffff"), None);
    }
}
