//! Questions to web interfaces, and files with a login.
//!
//! `curl` gets everything through its input, because other programs can see the arguments of a
//! program.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The user must log in (again).
    Login,
    Other(String),
}

pub(crate) fn other(e: impl ToString) -> Error {
    Error::Other(e.to_string())
}

/// `lines` are options of curl. Gives the status and the text of the answer.
pub(crate) fn curl(lines: &[(&str, String)], seconds: u32) -> Result<(u16, String), Error> {
    let mut config = String::new();
    for (name, value) in lines {
        if value.contains(['\n', '\r']) {
            return Err(other("a value with a wrong character"));
        }
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        config += &format!("{name} = \"{value}\"\n");
    }
    let mut child = Command::new("/usr/bin/curl")
        .args(["--silent", "--show-error", "--proto", "=https"])
        .args(["--max-time", &seconds.to_string()])
        .args(["--write-out", "\n%{http_code}", "--config", "-"])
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

/// Sends a form.
pub(crate) fn post(url: &str, form: &[(&str, &str)]) -> Result<(u16, String), Error> {
    let mut lines = vec![
        ("url", url.to_string()),
        ("header", "Accept: application/json".into()),
    ];
    let data = |(name, value): &(&str, &str)| ("data", format!("{name}={}", encode(value)));
    lines.extend(form.iter().map(data));
    curl(&lines, 10)
}

pub(crate) fn short(body: &str) -> String {
    body.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Only the user can read the file. It is first complete and then in its place, so that a crash
/// does not lose the login.
pub(crate) fn save_secret(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    let mut file = std::fs::File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&new)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(text.as_bytes())?;
    std::fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_cannot_add_an_option_to_curl() {
        assert!(curl(&[("url", "x\"\noutput = \"y".into())], 1).is_err());
        // Without the change of the quote, this is a wrong option and not a wrong address.
        let answer = curl(&[("url", "file:///x\" output = \"y".into())], 1);
        assert!(
            matches!(answer, Err(Error::Other(e)) if e.contains("rotocol") || e.contains("URL"))
        );
        assert_eq!(encode("spotify:track:1"), "spotify%3Atrack%3A1");
    }
}
