//! What Spotify plays, through its AppleScript commands. Nothing here starts Spotify.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One `osascript` that asks many times costs much less than one for each question. It ends by
/// itself after a minute, so that it does not stay when our program is killed.
const WATCH: &str = r#"repeat 120 times
    set answer to "closed"
    if application id "com.spotify.client" is running then
        tell application id "com.spotify.client"
            try
                set answer to (player state as text) & "|" & (id of current track) & "|" & (artwork url of current track) & "|" & (artist of current track)
            end try
        end tell
    end if
    log answer
    delay 0.5
end repeat"#;
/// The wait after a watcher that failed, for example because there is no Spotify.
const AGAIN: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub playing: bool,
    pub id: String,
    pub artwork: Option<String>,
    /// The voice of the Spotify DJ, which is no real track.
    pub dj: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PlayPause,
    Next,
    Previous,
}

/// Reports what Spotify plays, two times each second, until it is dropped.
pub struct Watch {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Watch {
    /// `report` gets None when Spotify is closed or has no track. It returns false to stop.
    pub fn start(report: impl Fn(Option<Track>) -> bool + Send + 'static) -> Self {
        let watch = Self {
            stop: Arc::default(),
            child: Arc::default(),
        };
        let (stop, child) = (watch.stop.clone(), watch.child.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let mut answers = 0;
                let lines = {
                    let mut child = child.lock().unwrap();
                    let started = script(WATCH).stderr(Stdio::piped()).spawn();
                    *child = started.map_err(|e| log::warn!("osascript: {e}")).ok();
                    child.as_mut().and_then(|c| c.stderr.take())
                };
                for line in lines.into_iter().flat_map(|l| BufReader::new(l).lines()) {
                    let Ok(line) = line else { break };
                    if stop.load(Ordering::Relaxed) || !report(read(&line)) {
                        break;
                    }
                    answers += 1;
                }
                end(&child);
                if answers < 2 && !stop.load(Ordering::Relaxed) {
                    log::debug!("the Spotify watcher stopped");
                    std::thread::sleep(AGAIN);
                }
            }
        });
        watch
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        end(&self.child);
    }
}

fn end(child: &Mutex<Option<Child>>) {
    if let Some(mut child) = child.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn read(line: &str) -> Option<Track> {
    let mut parts = line.splitn(4, '|');
    let (state, id, artwork, artist) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let artwork = artwork.starts_with("https://").then(|| artwork.to_string());
    Some(Track {
        playing: state == "playing",
        dj: artwork.is_none() && (id.starts_with("spotify:media:") || artist.starts_with("DJ")),
        id: id.into(),
        artwork,
    })
}

/// Waits until Spotify did it.
pub fn act(action: Action) {
    let word = match action {
        Action::PlayPause => "playpause",
        Action::Next => "next track",
        Action::Previous => "previous track",
    };
    let text = format!("if application id \"com.spotify.client\" is running then tell application id \"com.spotify.client\" to {word}");
    match script(&text).stderr(Stdio::null()).status() {
        Ok(status) if status.success() => {}
        _ => log::warn!("Spotify did not do \"{word}\""),
    }
}

fn script(text: &str) -> Command {
    let mut command = Command::new("/usr/bin/osascript");
    command
        .args(["-e", text])
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command
}

/// Loads an album picture from the web.
pub fn artwork(url: &str) -> Option<Vec<u8>> {
    let out = Command::new("/usr/bin/curl")
        .args(["--silent", "--fail", "--location", "--proto", "=https"])
        .args([
            "--max-time",
            "10",
            "--max-filesize",
            "5000000",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_track_the_dj_and_a_closed_spotify() {
        let track = read("playing|spotify:track:1|https://i.scdn.co/image/a|Me | You").unwrap();
        assert!(track.playing && !track.dj);
        assert_eq!(track.artwork.as_deref(), Some("https://i.scdn.co/image/a"));
        let dj = read("paused|spotify:media:x||DJ X").unwrap();
        assert!(!dj.playing && dj.dj && dj.artwork.is_none());
        assert_eq!(read("closed"), None);
    }
}
