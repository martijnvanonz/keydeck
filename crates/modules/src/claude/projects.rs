//! The projects file: a name, a colour and an icon for each project folder.
//!
//! `~/.config/keydeck/projects.json`, or else the file of ClaudeDeck,
//! `~/.config/logi-desk/projects.json`. It can have comments.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::Value;

use crate::draw;

/// The size of the tile in the picture of a key. A larger icon only costs time in each frame.
const ICON: u32 = 104;
/// The most projects in the list of the plus key.
const MOST: usize = 28;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Project {
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
    /// "#rrggbb"
    #[serde(default)]
    pub color: Option<String>,
    /// A PNG, JPEG or SVG file. A relative path starts in the folder of the projects file.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub letters: Option<String>,
}

/// How a project looks on a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub name: String,
    pub letters: String,
    pub colour: [u8; 3],
    /// The bytes of the icon.
    pub icon: Option<std::sync::Arc<[u8]>>,
}

pub struct Projects {
    home: PathBuf,
    file: Option<(PathBuf, SystemTime)>,
    projects: Vec<Project>,
    icons: BTreeMap<PathBuf, Option<std::sync::Arc<[u8]>>>,
}

impl Projects {
    pub fn new(home: PathBuf) -> Self {
        let mut projects = Self {
            home,
            file: None,
            projects: Vec::new(),
            icons: BTreeMap::new(),
        };
        projects.reload();
        projects
    }

    /// Reads the file again when it changed.
    pub fn reload(&mut self) {
        let file = ["keydeck", "logi-desk"].iter().find_map(|folder| {
            let path = self.home.join(".config").join(folder).join("projects.json");
            let time = path.metadata().ok()?.modified().ok()?;
            Some((path, time))
        });
        if file == self.file {
            return;
        }
        self.icons.clear();
        self.projects.clear();
        if let Some((path, _)) = &file {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            match json5::from_str(&text) {
                Ok(projects) => self.projects = projects,
                Err(e) => log::warn!("the projects file {} has an error: {e}", path.display()),
            }
        }
        self.file = file;
    }

    pub fn look(&mut self, folder: &str) -> Look {
        let folder = Path::new(folder.trim_end_matches('/'));
        let project = self
            .projects
            .iter()
            .filter(|p| folder.starts_with(self.expand(&p.path)))
            .max_by_key(|p| self.expand(&p.path).as_os_str().len())
            .cloned()
            .unwrap_or_default();
        let given = |text: &Option<String>| text.clone().filter(|t| !t.is_empty());
        let name = given(&project.name).unwrap_or_else(|| {
            let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
            name.unwrap_or_else(|| "claude".into())
        });
        Look {
            letters: given(&project.letters).unwrap_or_else(|| letters(&name)),
            colour: given(&project.color)
                .and_then(|c| hex(&c))
                .unwrap_or_else(|| colour_of(&name)),
            icon: given(&project.icon).and_then(|i| self.icon(&i)),
            name,
        }
    }

    /// `repo` is as `owner/name` on GitHub. The folder of a project knows where it comes from.
    pub fn look_of_repo(&mut self, repo: &str) -> Look {
        let from_here = |p: &&Project| {
            let config = self.expand(&p.path).join(".git/config");
            let text = std::fs::read_to_string(config).unwrap_or_default();
            text.lines().any(|line| is_repo(line, repo))
        };
        let folder = self.projects.iter().find(from_here).map(|p| p.path.clone());
        match folder {
            Some(path) => self.look(&self.expand(&path).to_string_lossy()),
            None => self.look(&format!("/{}", repo.rsplit('/').next().unwrap_or(repo))),
        }
    }

    /// The folders for the plus key: first those of the projects file, then those where Claude
    /// Code ran last.
    pub fn folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = Vec::new();
        let own = self.projects.iter().map(|p| self.expand(&p.path));
        for path in own.chain(self.recent()) {
            let folder = path.to_string_lossy().into_owned();
            if folders.len() < MOST && path.is_dir() && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders
    }

    fn recent(&self) -> Vec<PathBuf> {
        let text = std::fs::read_to_string(self.home.join(".claude.json")).unwrap_or_default();
        let json: Value = serde_json::from_str(&text).unwrap_or_default();
        let Some(projects) = json.get("projects").and_then(Value::as_object) else {
            return Vec::new();
        };
        let mut recent: Vec<(SystemTime, PathBuf)> = projects
            .keys()
            .map(|p| PathBuf::from(p.trim_end_matches('/')))
            .filter(|p| *p != self.home && !p.as_os_str().is_empty())
            .filter_map(|p| {
                // Claude Code keeps the history of a folder under this name.
                let name: String = p
                    .to_string_lossy()
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '-' })
                    .collect();
                let history = self.home.join(".claude/projects").join(name);
                Some((history.metadata().ok()?.modified().ok()?, p))
            })
            .collect();
        recent.sort_by(|a, b| b.cmp(a));
        recent.into_iter().map(|(_, p)| p).collect()
    }

    fn expand(&self, path: &str) -> PathBuf {
        let path = path.trim_end_matches('/');
        path.strip_prefix("~/")
            .map_or_else(|| path.into(), |rest| self.home.join(rest))
    }

    fn icon(&mut self, icon: &str) -> Option<std::sync::Arc<[u8]>> {
        let path = self.expand(icon);
        let folder = self.file.as_ref().and_then(|(f, _)| f.parent());
        let path = folder.map_or(path.clone(), |f| f.join(&path));
        self.icons
            .entry(path)
            .or_insert_with_key(|path| {
                let bytes = std::fs::read(path)
                    .map_err(|e| log::warn!("cannot read the icon {}: {e}", path.display()))
                    .ok()?;
                Some(draw::shrink(bytes, ICON).into())
            })
            .clone()
    }
}

/// True for a line as `url = git@github.com:owner/name.git`.
fn is_repo(line: &str, repo: &str) -> bool {
    let Some(url) = line.trim().strip_prefix("url = ") else {
        return false;
    };
    let url = url.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = url.rsplit(['/', ':']);
    let (name, owner) = (parts.next(), parts.next());
    let Some((repo_owner, repo_name)) = repo.split_once('/') else {
        return false;
    };
    url.contains("github.com")
        && name.is_some_and(|n| n.eq_ignore_ascii_case(repo_name))
        && owner.is_some_and(|o| o.eq_ignore_ascii_case(repo_owner))
}

/// Two letters: "my-app" gives MA, "website" gives WE.
fn letters(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(['-', '_', ' ', '.'])
        .filter(|p| !p.is_empty())
        .collect();
    let letters: String = match parts[..] {
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
        _ => name.chars().take(2).collect(),
    };
    letters.to_uppercase()
}

fn hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// The same name always gives the same colour, also the same as in ClaudeDeck.
fn colour_of(name: &str) -> [u8; 3] {
    let hash = name
        .to_lowercase()
        .encode_utf16()
        .fold(2_166_136_261u32, |h, c| {
            (h ^ u32::from(c)).wrapping_mul(16_777_619)
        });
    let (hue, saturation, lightness) = (f64::from(hash % 360), 0.55, 0.40f64);
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - c / 2.0;
    let rgb = match hue as u32 / 60 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    rgb.map(|v| ((v + m) * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str, file: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("keydeck-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".config/logi-desk")).unwrap();
        std::fs::write(home.join(".config/logi-desk/projects.json"), file).unwrap();
        home
    }

    #[test]
    fn a_folder_knows_its_repo() {
        for url in [
            "\turl = git@github.com:Me/App.git",
            "\turl = https://github.com/me/app",
        ] {
            assert!(is_repo(url, "me/app"), "{url}");
        }
        assert!(!is_repo("\turl = git@github.com:you/app.git", "me/app"));
        assert!(!is_repo("\turl = git@example.com:me/app.git", "me/app"));
        assert!(!is_repo("[remote \"origin\"]", "me/app"));
    }

    #[test]
    fn the_longest_folder_wins_and_comments_are_fine() {
        let home = home(
            "look",
            r##"[
                // a comment
                {"path": "~/code", "name": "All"},
                {"path": "~/code/app", "name": "My App", "color": "#0f766e"},
            ]"##,
        );
        let mut projects = Projects::new(home.clone());
        let mut look = |folder: &str| projects.look(&home.join(folder).to_string_lossy());
        let app = look("code/app/src");
        assert_eq!((&*app.name, &*app.letters), ("My App", "MA"));
        assert_eq!(app.colour, [0x0f, 0x76, 0x6e]);
        assert_eq!(look("code/app-2").name, "All");
        let other = look("else/website");
        assert_eq!((&*other.name, &*other.letters), ("website", "WE"));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_list_has_the_projects_first_and_then_the_recent_folders() {
        let home = home("list", r#"[{"path": "~/b"}, {"path": "~/gone"}]"#);
        let text = |p: &str| home.join(p).to_string_lossy().into_owned();
        for folder in ["a", "b"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
            let name: String = text(folder)
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect();
            std::fs::create_dir_all(home.join(".claude/projects").join(name)).unwrap();
        }
        let json =
            serde_json::json!({"projects": {text("a"): {}, text("b"): {}, text("never"): {}}});
        std::fs::write(home.join(".claude.json"), json.to_string()).unwrap();
        assert_eq!(
            Projects::new(home.clone()).folders(),
            [text("b"), text("a")]
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_large_icon_becomes_small() {
        let mut png = std::io::Cursor::new(Vec::new());
        let large = image::RgbImage::new(600, 400);
        large.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let icon = image::load_from_memory(&draw::shrink(png.into_inner(), ICON)).unwrap();
        assert_eq!((icon.width(), icon.height()), (ICON, ICON));
        assert_eq!(draw::shrink(b"<svg/>".to_vec(), ICON), b"<svg/>");
    }
}
