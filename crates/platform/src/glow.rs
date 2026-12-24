//! A short coloured glow around the iTerm window that is in front.
//!
//! A window needs the main thread of a program, so the glow is a program of its own:
//! `keydeck glow "#rrggbb"`. It ends by itself.

use std::process::{Command, Stdio};

use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSScreen,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGPath, CGWindowListCopyWindowInfo, CGWindowListOption};
use objc2_foundation::{ns_string, NSArray, NSDate, NSDictionary, NSNumber, NSRunLoop, NSString};
use objc2_quartz_core::{CAKeyframeAnimation, CALayer, CAShapeLayer};

const SECONDS: f64 = 1.3;
/// The room for the glow around the window.
const MARGIN: f64 = 44.0;

/// Starts the glow and does not wait for it.
pub fn start(colour: &str) {
    let started = std::env::current_exe().and_then(|program| {
        Command::new(program)
            .args(["glow", colour])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    match started {
        // Without this wait, the ended program stays in the process list.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => log::warn!("no glow: {e}"),
    }
}

/// The glow itself. It must run on the main thread, and takes a bit more than a second.
pub fn show(colour: &str) -> Result<(), &'static str> {
    let main = MainThreadMarker::new().ok_or("the glow must run on the main thread")?;
    // Give the window time to come to the front.
    std::thread::sleep(std::time::Duration::from_millis(120));
    let target = front_window().ok_or("there is no iTerm window")?;
    let screens = NSScreen::screens(main);
    let height = screens
        .firstObject()
        .ok_or("no screen")?
        .frame()
        .size
        .height;
    let (w, h) = (target.size.width, target.size.height);
    // Windows count from the bottom left, the window list from the top left.
    let frame = CGRect::new(
        CGPoint::new(
            target.origin.x - MARGIN,
            height - target.origin.y - h - MARGIN,
        ),
        CGSize::new(w + 2.0 * MARGIN, h + 2.0 * MARGIN),
    );

    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    // The window lives until the end of this program, and nobody closes it.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.setLevel(NSScreenSaverWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    let view = NSView::initWithFrame(
        NSView::alloc(main),
        CGRect::new(CGPoint::new(0.0, 0.0), frame.size),
    );
    view.setWantsLayer(true);

    let inside = CGRect::new(
        CGPoint::new(MARGIN - 3.0, MARGIN - 3.0),
        CGSize::new(w + 6.0, h + 6.0),
    );
    // No transform: the pointer is null.
    let path = unsafe { CGPath::with_rounded_rect(inside, 14.0, 14.0, std::ptr::null()) };
    let colour = bright(colour);
    let glow = CALayer::layer();
    // A wide soft light, and a sharp bright line.
    for (width, radius, opacity) in [(18.0, 34.0, 0.6), (7.0, 14.0, 1.0)] {
        let ring = CAShapeLayer::layer();
        ring.setPath(Some(&path));
        ring.setFillColor(None);
        ring.setStrokeColor(Some(&colour.CGColor()));
        ring.setLineWidth(width);
        ring.setShadowColor(Some(&colour.CGColor()));
        ring.setShadowRadius(radius);
        ring.setShadowOpacity(1.0);
        ring.setShadowOffset(CGSize::new(0.0, 0.0));
        ring.setOpacity(opacity);
        glow.addSublayer(&ring);
    }
    glow.setOpacity(0.0);
    view.layer().ok_or("no layer")?.addSublayer(&glow);
    window.setContentView(Some(&view));
    window.orderFrontRegardless();

    let numbers = |all: [f64; 4]| NSArray::from_retained_slice(&all.map(NSNumber::new_f64));
    let animation = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
    // The values are numbers, as "opacity" needs.
    unsafe { animation.setValues(Some(numbers([0.0, 1.0, 1.0, 0.0]).cast_unchecked())) };
    animation.setKeyTimes(Some(&numbers([0.0, 0.15, 0.55, 1.0])));
    objc2_quartz_core::CAMediaTiming::setDuration(&*animation, SECONDS);
    glow.addAnimation_forKey(&animation, Some(ns_string!("glow")));
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(SECONDS + 0.05));
    Ok(())
}

/// The frame of the first iTerm window, from the front to the back.
fn front_window() -> Option<CGRect> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let list = CGWindowListCopyWindowInfo(options, 0)?;
    // A CFArray is also an NSArray, and macOS says that it holds dictionaries with text keys.
    let list: &NSArray<NSDictionary<NSString>> = unsafe { &*std::ptr::from_ref(&*list).cast() };
    list.iter().find_map(|info| {
        let owner = info.objectForKey(ns_string!("kCGWindowOwnerName"))?;
        let layer = info.objectForKey(ns_string!("kCGWindowLayer"))?;
        let bounds = info.objectForKey(ns_string!("kCGWindowBounds"))?;
        if owner.downcast_ref::<NSString>()?.to_string() != "iTerm2"
            || layer.downcast_ref::<NSNumber>()?.as_i64() != 0
        {
            return None;
        }
        let bounds = bounds.downcast_ref::<NSDictionary>()?;
        let number = |name: &NSString| {
            Some(
                bounds
                    .objectForKey(name)?
                    .downcast_ref::<NSNumber>()?
                    .as_f64(),
            )
        };
        let (w, h) = (number(ns_string!("Width"))?, number(ns_string!("Height"))?);
        let origin = CGPoint::new(number(ns_string!("X"))?, number(ns_string!("Y"))?);
        (w > 120.0 && h > 80.0).then(|| CGRect::new(origin, CGSize::new(w, h)))
    })
}

/// A dark colour gives a glow that nobody sees, so it becomes bright. Grey becomes white.
fn bright(hex: &str) -> objc2::rc::Retained<NSColor> {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0xff_ffff);
    let [_, r, g, b] = value.to_be_bytes().map(|c| f64::from(c) / 255.0);
    let colour = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0);
    if colour.saturationComponent() < 0.15 {
        return NSColor::whiteColor();
    }
    NSColor::colorWithHue_saturation_brightness_alpha(
        colour.hueComponent(),
        colour.saturationComponent().max(0.55),
        colour.brightnessComponent().max(0.95),
        1.0,
    )
}
