//! Opens apps, files and web pages, and reads the icon of an app.

use std::process::Command;

use objc2::AllocAnyThread;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSColorRenderingIntent, NSColorSpace, NSWorkspace,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// Opens a web address, an app or a file, as a double click does. It waits until macOS took it.
pub fn open(target: &str) -> Result<(), String> {
    run(&[target])
}

/// Opens an app by its name, or brings it to the front.
pub fn open_app(name: &str) -> Result<(), String> {
    run(&["-a", name])
}

fn run(args: &[&str]) -> Result<(), String> {
    let out = Command::new("/usr/bin/open")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

/// The path of an app with this name, for example "Calendar".
pub fn find_app(name: &str) -> Option<String> {
    let own = format!("{}/Applications", std::env::var("HOME").unwrap_or_default());
    let folders = [
        "/Applications",
        "/System/Applications",
        "/System/Applications/Utilities",
        "/System/Library/CoreServices",
        &own,
    ];
    let name = name.trim_end_matches(".app");
    let mut paths = folders.iter().map(|f| format!("{f}/{name}.app"));
    paths.find(|p| std::path::Path::new(p).exists())
}

/// The icon of an app or a file, as PNG.
pub fn icon(path: &str) -> Option<Vec<u8>> {
    if !std::path::Path::new(path).exists() {
        return None;
    }
    let image = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path));
    let mut size = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(256.0, 256.0));
    // `size` lives longer than the call, and there are no hints.
    let image = unsafe { image.CGImageForProposedRect_context_hints(&mut size, None, None) }?;
    png(&image)
}

/// Without the change to sRGB, the colours are those of the screen, and too pale on the keypad.
fn png(image: &CGImage) -> Option<Vec<u8>> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image)
        .bitmapImageRepByConvertingToColorSpace_renderingIntent(
            &NSColorSpace::sRGBColorSpace(),
            NSColorRenderingIntent::Default,
        )?;
    // An empty dictionary has no value of a wrong type.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_icon_of_an_app() {
        let png = icon("/System/Applications/Calculator.app").unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(icon("/no/such.app"), None);
    }

    #[test]
    fn the_name_of_an_app_is_enough() {
        let path = Some("/System/Applications/Calculator.app".to_string());
        assert_eq!(find_app("Calculator"), path);
        assert_eq!(find_app("Calculator.app"), path);
        assert_eq!(find_app("No Such App"), None);
    }

    #[test]
    fn a_wrong_target_is_an_error() {
        assert!(open("/no/such.app").is_err());
    }
}
