# Architecture

```
 modules    claude, media, launcher, now-playing, ...   what a key shows, what a push does
 engine     pages, layout, settings, frame timer, calm mode
 render     SVG / image / animation -> JPEG, made one time
 device     Surface: MX Keypad | fake keypad
 platform   macOS only: Logi pause, media keys, apps, system load
```

A layer knows only the layers below it. `platform` is used by modules and by the main program,
never by `device`, `render` or `engine`. Example: the main program reads the system load, and
tells the engine "calm on" or "calm off" with a message.

| Crate | State |
|---|---|
| `crates/device` | ready (step 1), tested on the keypad |
| `crates/platform` | Logi pause only |
| `crates/cli` | test commands only |
| `crates/engine` | gestures only (one to three taps, long press) |
| `render`, `modules` | step 2 and later |

## Rules

1. **Modules and the engine only exchange messages.** No callbacks and no shared memory. All
   messages are plain data that can become JSON, so that a module can later be a separate program
   in any language, on a local socket.
2. **A module knows an instance, not a key.** One module can be on many keys. The engine decides
   which key an instance is on.
3. **A hidden key costs nothing.** After `Disappeared` a module stops its work for that instance.
4. **Send only what changed.** The engine compares pictures. The surface keeps only the newest
   picture of each key.
5. **The main thread belongs to the user interface** (menu bar, simulator window): macOS needs that.
   The engine, the device and the modules have their own threads.
6. **Tests need no keypad.** `FakeSurface` gets the same JPEG bytes and can save the panel as PNG.

## Messages between engine and module (step 2)

Engine to module:

| Message | Data |
|---|---|
| `Appeared` | instance, key type, settings, key size |
| `Disappeared` | instance |
| `Down`, `Up` | instance |
| `Gesture` | instance, and `Tap`, `DoubleTap`, `TripleTap` or `LongPress` |

Module to engine:

| Message | Data |
|---|---|
| `SetPicture` | instance, and one of: SVG, image, or frames with a time for each frame |

A key has up to four actions: tap, double tap, triple tap and long press. The settings say which ones
a key has. The highest number of taps acts at once on release. A lower number first waits 250 ms.

## Limits of the keypad that the design must respect

- The screen takes **one update each 33 ms** (about 29 per second). One update can hold all 9 keys.
  So the engine has one clock for all animations, and the driver puts all changed keys in one update.
- An update has room for about 61 KB. Nine keys fit when each JPEG is smaller than about 6.8 KB
  (quality 80 to 90 for normal pictures). Larger pictures need more updates and lower the frame rate.
