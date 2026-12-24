//! The liked songs of Spotify, through its web interface. AppleScript cannot read or change them.
//!
//! The user logs in one time in the browser (the PKCE flow, which needs no secret). The file with
//! the login can only be read by the user. `curl` gets all secrets through its input, because
//! other programs can see the arguments of a program.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::Value;

const TOKEN: &str = "https://accounts.spotify.com/api/token";
const LIBRARY: &str = "https://api.spotify.com/v1/me/library";
/// The user has this long to log in.
const LOGIN: Duration = Duration::from_secs(180);
/// Spotify accepts every port, but the path must be the one of the registration.
const PORT: u16 = 8000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The user must log in (again).
    Login,
    Other(String),
}

fn other(e: impl ToString) -> Error {
    Error::Other(e.to_string())
}

pub struct Library {
    client_id: String,
    file: PathBuf,
    /// The key for the web interface, and when it ends.
    access: Option<(String, Instant)>,
}

impl Library {
    /// `file` keeps the login.
    pub fn new(client_id: &str, file: PathBuf) -> Self {
        Self {
            client_id: client_id.into(),
            file,
            access: None,
        }
    }

    /// `track` is as `spotify:track:...`.
    pub fn is_liked(&mut self, track: &str) -> Result<bool, Error> {
        let url = format!("{LIBRARY}/contains?uris={}", encode(track));
        let body = self.call("GET", &url)?;
        let answer: Value = serde_json::from_str(&body).map_err(other)?;
        answer[0]
            .as_bool()
            .ok_or_else(|| other("an answer that is not a list"))
    }

    pub fn like(&mut self, track: &str, on: bool) -> Result<(), Error> {
        let url = format!("{LIBRARY}?uris={}", encode(track));
        self.call(if on { "PUT" } else { "DELETE" }, &url).map(drop)
    }

    fn call(&mut self, method: &str, url: &str) -> Result<String, Error> {
        for again in [true, false] {
            let access = self.access()?;
            let mut lines = vec![
                ("url", url.to_string()),
                ("request", method.to_string()),
                ("header", format!("Authorization: Bearer {access}")),
            ];
            if method != "GET" {
                lines.push(("header", "Content-Length: 0".into()));
            }
            match curl(&lines)? {
                (200..=299, body) => return Ok(body),
                (401, _) if again => self.access = None,
                (401, _) => return Err(Error::Login),
                (status, body) => return Err(other(format!("{status} {}", short(&body)))),
            }
        }
        Err(Error::Login)
    }

    fn access(&mut self) -> Result<String, Error> {
        if let Some((access, _)) = self.access.as_ref().filter(|(_, t)| *t > Instant::now()) {
            return Ok(access.clone());
        }
        let refresh = std::fs::read_to_string(&self.file).map_err(|_| Error::Login)?;
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.trim()),
            ("client_id", &self.client_id),
        ];
        match post(&form)? {
            (200, body) => self.keep(&body),
            // The login ended, or the user took it back.
            (400 | 401, body) => {
                log::warn!("Spotify wants a new login: {}", short(&body));
                Err(Error::Login)
            }
            (status, body) => Err(other(format!("{status} {}", short(&body)))),
        }
    }

    fn keep(&mut self, body: &str) -> Result<String, Error> {
        let answer: Value = serde_json::from_str(body).map_err(other)?;
        let access = answer["access_token"].as_str().ok_or(Error::Login)?;
        let seconds = answer["expires_in"].as_u64().unwrap_or(3600);
        // Spotify can give a new one each time.
        if let Some(refresh) = answer["refresh_token"].as_str() {
            self.save(refresh).map_err(other)?;
        }
        let end = Instant::now() + Duration::from_secs(seconds.saturating_sub(60));
        self.access = Some((access.into(), end));
        Ok(access.into())
    }

    fn save(&self, refresh: &str) -> std::io::Result<()> {
        // First complete and then in its place, so that a crash does not lose the login.
        let new = self.file.with_extension("new");
        let mut file = std::fs::File::options()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&new)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(refresh.as_bytes())?;
        std::fs::rename(new, &self.file)
    }

    /// Opens the browser, and waits until the user allowed it.
    pub fn login(&mut self) -> Result<(), Error> {
        let listener = TcpListener::bind(("127.0.0.1", PORT))
            .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
            .map_err(other)?;
        let port = listener.local_addr().map_err(other)?.port();
        let back = format!("http://127.0.0.1:{port}/callback");
        let (verifier, state) = (random()?, random()?);
        let url = format!(
            "https://accounts.spotify.com/authorize?response_type=code&client_id={}&redirect_uri={}&state={state}&scope={}&code_challenge_method=S256&code_challenge={}",
            encode(&self.client_id),
            encode(&back),
            encode("user-library-read user-library-modify"),
            challenge(&verifier)
        );
        crate::open::open(&url).map_err(other)?;
        let code = wait_for_code(&listener, &state)?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &back),
            ("client_id", &self.client_id),
            ("code_verifier", &verifier),
        ];
        match post(&form)? {
            (200, body) => self.keep(&body).map(drop),
            (status, body) => Err(other(format!("{status} {}", short(&body)))),
        }
    }
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String, Error> {
    listener.set_nonblocking(true).map_err(other)?;
    let until = Instant::now() + LOGIN;
    while Instant::now() < until {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        // Anything else, as the icon of the page, or a page that guesses, changes nothing.
        match visit(stream, state) {
            Some(Ok(code)) => return Ok(code),
            Some(Err(why)) => return Err(other(format!("the login stopped: {why}"))),
            None => {}
        }
    }
    Err(other("nobody logged in"))
}

fn visit(mut stream: TcpStream, state: &str) -> Option<Result<String, String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut bytes = [0u8; 8192];
    let mut size = 0;
    while size < bytes.len() && !bytes[..size].windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut bytes[size..]) {
            Ok(n) if n > 0 => size += n,
            _ => break,
        }
    }
    let answer = read_request(&String::from_utf8_lossy(&bytes[..size]), state);
    let (status, text) = match &answer {
        Some(Ok(_)) => ("200 OK", "keydeck is connected. You can close this page."),
        Some(Err(_)) => ("200 OK", "keydeck is not connected."),
        None => ("404 Not Found", "This is not here."),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    answer
}

/// The code of the login, or why there is none. None when it is another request.
fn read_request(request: &str, state: &str) -> Option<Result<String, String>> {
    let path = request.strip_prefix("GET ")?.split(' ').next()?;
    let query = path.strip_prefix("/callback?")?;
    let get = |name: &str| {
        let mut parts = query.split('&').filter_map(|p| p.split_once('='));
        parts.find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    };
    if get("state")? != state {
        return None;
    }
    match get("code") {
        Some(code) => Some(Ok(code)),
        None => Some(Err(get("error").unwrap_or_default())),
    }
}

fn post(form: &[(&str, &str)]) -> Result<(u16, String), Error> {
    let mut lines = vec![("url", TOKEN.to_string())];
    // Already encoded, or made of characters that need no change.
    let data = |(name, value): &(&str, &str)| ("data", format!("{name}={}", encode(value)));
    lines.extend(form.iter().map(data));
    curl(&lines)
}

/// The status and the text of the answer.
fn curl(lines: &[(&str, String)]) -> Result<(u16, String), Error> {
    let mut config = String::new();
    for (name, value) in lines {
        if value.contains(['"', '\\', '\n', '\r']) {
            return Err(other("a value with a wrong character"));
        }
        config += &format!("{name} = \"{value}\"\n");
    }
    let mut child = Command::new("/usr/bin/curl")
        .args(["--silent", "--show-error", "--proto", "=https"])
        .args(["--max-time", "10", "--write-out", "\n%{http_code}"])
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(other)?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(config.as_bytes()).map_err(other)?;
    }
    let out = child.wait_with_output().map_err(other)?;
    if !out.status.success() {
        return Err(other(String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, status) = text.rsplit_once('\n').ok_or_else(|| other("no answer"))?;
    Ok((status.parse().map_err(other)?, body.into()))
}

fn short(body: &str) -> String {
    body.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn random() -> Result<String, Error> {
    let mut bytes = [0u8; 48];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

extern "C" {
    /// Part of macOS (CommonCrypto).
    fn CC_SHA256(data: *const u8, size: u32, hash: *mut u8) -> *mut u8;
}

fn challenge(verifier: &str) -> String {
    let mut hash = [0u8; 32];
    // SAFETY: the function reads `size` bytes and writes 32.
    unsafe { CC_SHA256(verifier.as_ptr(), verifier.len() as u32, hash.as_mut_ptr()) };
    URL_SAFE_NO_PAD.encode(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_one_of_the_standard() {
        // The example of RFC 7636.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (a, b) = (random().unwrap(), random().unwrap());
        assert!(a != b && (43..=128).contains(&a.len()));
    }

    #[test]
    fn only_our_own_login_is_accepted() {
        let read = |path: &str| read_request(&format!("GET {path} HTTP/1.1\r\n\r\n"), "s1");
        assert_eq!(read("/callback?code=abc&state=s1"), Some(Ok("abc".into())));
        assert_eq!(read("/callback?code=abc&state=other"), None);
        assert_eq!(read("/callback?code=abc"), None);
        assert_eq!(read("/favicon.ico"), None);
        let no = read("/callback?error=access_denied&state=s1");
        assert_eq!(no, Some(Err("access_denied".into())));
    }

    #[test]
    fn the_browser_brings_the_code() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let browser = std::thread::spawn(move || {
            let get = |path: &str| {
                let mut stream = TcpStream::connect(address).unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut text = String::new();
                stream.read_to_string(&mut text).unwrap();
                text
            };
            assert!(get("/favicon.ico").starts_with("HTTP/1.1 404"));
            assert!(get("/callback?code=abc&state=s1").contains("is connected"));
        });
        assert_eq!(wait_for_code(&listener, "s1"), Ok("abc".into()));
        browser.join().unwrap();
    }

    #[test]
    fn the_login_is_only_for_the_user() {
        let file = std::env::temp_dir().join(format!("keydeck-login-{}", std::process::id()));
        let mut library = Library::new("id", file.clone());
        assert_eq!(library.is_liked("spotify:track:1"), Err(Error::Login));
        let answer = r#"{"access_token":"a","refresh_token":"r","expires_in":3600}"#;
        assert_eq!(library.keep(answer), Ok("a".into()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "r");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(library.access(), Ok("a".into()));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_value_cannot_add_an_option_to_curl() {
        assert!(curl(&[("url", "x\"\noutput = \"y".into())]).is_err());
        assert_eq!(encode("spotify:track:1"), "spotify%3Atrack%3A1");
    }
}
