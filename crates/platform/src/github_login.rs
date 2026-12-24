//! The login of keydeck at GitHub, for people without the program `gh`.
//!
//! It is a GitHub App that can only read. The user types a short code on a page of GitHub (the
//! device flow, which needs no secret). It only sees the private projects of accounts where the
//! user installed the app.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::web::{self, other, short, Error};

/// Not a secret: it says which app asks.
const CLIENT_ID: &str = "Iv23liEj7owPRbgPoLtr";
const CODE: &str = "https://github.com/login/device/code";
const TOKEN: &str = "https://github.com/login/oauth/access_token";
/// Where the user chooses the accounts and projects that keydeck can read.
pub const INSTALL: &str = "https://github.com/apps/keydeck-login/installations/new";

/// What the user types, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub text: String,
    pub page: String,
    device: String,
    interval: Duration,
    until: Instant,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Saved {
    access: String,
    /// Seconds since 1970.
    ends: u64,
    refresh: String,
}

pub struct Login {
    file: PathBuf,
}

#[derive(Debug, PartialEq)]
enum Poll {
    Wait,
    Slower,
    Done,
}

impl Login {
    pub fn new() -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        Self {
            file: home.join(".config/keydeck/github-login"),
        }
    }

    pub fn start(&self) -> Result<Code, Error> {
        let (_, body) = web::post(CODE, &[("client_id", CLIENT_ID)])?;
        let answer: Value = serde_json::from_str(&body).map_err(other)?;
        let text = |name: &str| answer[name].as_str().map(String::from);
        let (Some(code), Some(page), Some(device)) = (
            text("user_code"),
            text("verification_uri"),
            text("device_code"),
        ) else {
            return Err(other(short(&body)));
        };
        // It is opened in the browser.
        if !page.starts_with("https://github.com/") {
            return Err(other("a login page that is not of GitHub"));
        }
        let seconds = |name: &str, or| Duration::from_secs(answer[name].as_u64().unwrap_or(or));
        Ok(Code {
            text: code,
            page,
            device,
            interval: seconds("interval", 5),
            until: Instant::now() + seconds("expires_in", 900),
        })
    }

    /// Waits until the user typed the code.
    pub fn wait(&self, code: &Code) -> Result<(), Error> {
        let mut interval = code.interval;
        while Instant::now() < code.until {
            std::thread::sleep(interval);
            let form = [
                ("client_id", CLIENT_ID),
                ("device_code", &code.device),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ];
            let body = match web::post(TOKEN, &form) {
                Ok((_, body)) => body,
                // A short fault of the network must not stop the login.
                Err(e) => {
                    log::warn!("the login of GitHub: {e:?}");
                    continue;
                }
            };
            match self.keep(&body)? {
                Poll::Done => return Ok(()),
                Poll::Wait => {}
                Poll::Slower => interval += Duration::from_secs(5),
            }
        }
        Err(other("nobody typed the code"))
    }

    fn keep(&self, body: &str) -> Result<Poll, Error> {
        let answer: Value = serde_json::from_str(body).map_err(other)?;
        match answer["error"].as_str() {
            Some("authorization_pending") => return Ok(Poll::Wait),
            Some("slow_down") => return Ok(Poll::Slower),
            Some(why) => return Err(other(format!("the login stopped: {why}"))),
            None => {}
        }
        let text = |name: &str| answer[name].as_str().map(String::from);
        let access = text("access_token").ok_or_else(|| other("GitHub gave no login"))?;
        let saved = Saved {
            access,
            ends: now() + answer["expires_in"].as_u64().unwrap_or(8 * 3600),
            refresh: text("refresh_token").unwrap_or_default(),
        };
        let json = serde_json::to_string(&saved).map_err(other)?;
        web::save_secret(&self.file, &json).map_err(other)?;
        Ok(Poll::Done)
    }

    fn read(&self) -> Option<Saved> {
        serde_json::from_str(&std::fs::read_to_string(&self.file).ok()?).ok()
    }

    fn access(&self) -> Result<String, Error> {
        let saved = self.read().ok_or(Error::Login)?;
        if saved.ends > now() + 60 {
            return Ok(saved.access);
        }
        let form = [
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", &saved.refresh),
        ];
        let (_, body) = web::post(TOKEN, &form)?;
        if self.keep(&body).is_err() {
            // Each refresh token works one time. Another keydeck can have used it just now.
            std::thread::sleep(Duration::from_secs(2));
            if self.read().is_none_or(|new| new == saved) {
                log::warn!("GitHub wants a new login: {}", error_of(&body));
                return Err(Error::Login);
            }
        }
        self.read().map(|s| s.access).ok_or(Error::Login)
    }

    pub fn graphql(&self, query: &str, values: &[(&str, &str)]) -> Result<Value, Error> {
        let values: serde_json::Map<_, _> = values
            .iter()
            .map(|(name, value)| (name.to_string(), json!(value)))
            .collect();
        let body = json!({ "query": query, "variables": values }).to_string();
        self.call("https://api.github.com/graphql", Some(body))
    }

    /// If the user gave the app access to an account.
    pub fn is_installed(&self) -> Result<bool, Error> {
        let answer = self.call("https://api.github.com/user/installations", None)?;
        Ok(answer["total_count"].as_u64().unwrap_or(0) > 0)
    }

    fn call(&self, url: &str, body: Option<String>) -> Result<Value, Error> {
        let mut lines = vec![
            ("url", url.to_string()),
            (
                "header",
                format!("Authorization: Bearer {}", self.access()?),
            ),
        ];
        lines.extend(body.map(|b| ("data-raw", b)));
        match web::curl(&lines, 30)? {
            (200, body) => serde_json::from_str(&body).map_err(other),
            // The user took it back.
            (401, _) => Err(Error::Login),
            (status, body) => Err(other(format!("{status} {}", short(&body)))),
        }
    }
}

impl Default for Login {
    fn default() -> Self {
        Self::new()
    }
}

/// Never the full answer: it can hold a login.
fn error_of(body: &str) -> String {
    let answer: Value = serde_json::from_str(body).unwrap_or_default();
    answer["error"].as_str().unwrap_or("no reason").into()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn waits_for_the_user_and_keeps_the_login() {
        let file = std::env::temp_dir().join(format!("keydeck-github-{}", std::process::id()));
        let login = Login { file: file.clone() };
        assert_eq!(login.access(), Err(Error::Login));
        let keep = |body: &str| login.keep(body);
        assert_eq!(keep(r#"{"error":"authorization_pending"}"#), Ok(Poll::Wait));
        assert_eq!(keep(r#"{"error":"slow_down"}"#), Ok(Poll::Slower));
        assert!(keep(r#"{"error":"access_denied"}"#).is_err());
        assert!(!file.exists());
        let answer = r#"{"access_token":"a","refresh_token":"r","expires_in":28800}"#;
        assert_eq!(keep(answer), Ok(Poll::Done));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(login.access(), Ok("a".into()));
        std::fs::remove_file(file).unwrap();
    }
}
