//! The settings file. See `config.example.toml`.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;

use anyhow::Context;
use keydeck_device::ButtonId;
use serde::Deserialize;
use serde_json::{Map, Value};
use toml::Spanned;

use crate::gesture::{Gesture, Wanted};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// At least one.
    pub pages: Vec<Page>,
    /// Shows still pictures while the Mac is very busy.
    pub calm_when_busy: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub name: String,
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub button: ButtonId,
    pub module: String,
    pub key_type: String,
    pub settings: Map<String, Value>,
    pub actions: Actions,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Actions {
    pub tap: Option<Value>,
    pub double_tap: Option<Value>,
    pub triple_tap: Option<Value>,
    pub long_press: Option<Value>,
}

impl Actions {
    pub fn get(&self, gesture: Gesture) -> Option<&Value> {
        match gesture {
            Gesture::Tap => self.tap.as_ref(),
            Gesture::DoubleTap => self.double_tap.as_ref(),
            Gesture::TripleTap => self.triple_tap.as_ref(),
            Gesture::LongPress => self.long_press.as_ref(),
        }
    }

    pub fn wanted(&self) -> Wanted {
        Wanted {
            taps: if self.triple_tap.is_some() {
                3
            } else if self.double_tap.is_some() {
                2
            } else {
                1
            },
            long_press: self.long_press.is_some(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    calm_when_busy: bool,
    #[serde(default)]
    pages: Vec<RawPage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPage {
    #[serde(default)]
    name: String,
    #[serde(default)]
    keys: Vec<RawKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKey {
    key: Spanned<i64>,
    #[serde(rename = "type")]
    kind: Spanned<String>,
    #[serde(default)]
    settings: Map<String, Value>,
    tap: Option<Value>,
    double_tap: Option<Value>,
    triple_tap: Option<Value>,
    long_press: Option<Value>,
}

impl Config {
    /// `types` are the key types that exist, as "module.type". `keys` is the number of keys with a screen.
    pub fn load(path: &Path, types: &[&str], keys: u8) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read the settings file {}", path.display()))?;
        Self::parse(&text, types, keys)
            .with_context(|| format!("the settings file {} has an error", path.display()))
    }

    pub fn parse(text: &str, types: &[&str], keys: u8) -> anyhow::Result<Self> {
        let raw: RawConfig = toml::from_str(text)?;
        anyhow::ensure!(!raw.pages.is_empty(), "there is no [[pages]] in it");
        let pages = raw
            .pages
            .into_iter()
            .map(|page| read_page(page, text, types, keys))
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            pages,
            calm_when_busy: raw.calm_when_busy,
        })
    }
}

fn read_page(raw: RawPage, text: &str, types: &[&str], keys: u8) -> anyhow::Result<Page> {
    let mut used = BTreeSet::new();
    let mut read = |raw: RawKey| {
        let line = line(text, raw.key.span());
        let number = *raw.key.get_ref();
        anyhow::ensure!(
            (1..=i64::from(keys)).contains(&number),
            "line {line}: key {number} does not exist, use 1 to {keys}"
        );
        anyhow::ensure!(
            used.insert(number),
            "line {line}: key {number} is already on this page"
        );
        let line = self::line(text, raw.kind.span());
        let kind = raw.kind.get_ref();
        let known = types.contains(&kind.as_str());
        let (module, key_type) = kind.split_once('.').filter(|_| known).with_context(|| {
            format!(
                "line {line}: there is no type \"{kind}\", only: {}",
                types.join(", ")
            )
        })?;
        Ok(Key {
            button: number as ButtonId - 1,
            module: module.into(),
            key_type: key_type.into(),
            settings: raw.settings,
            actions: Actions {
                tap: raw.tap,
                double_tap: raw.double_tap,
                triple_tap: raw.triple_tap,
                long_press: raw.long_press,
            },
        })
    };
    let keys = raw
        .keys
        .into_iter()
        .map(&mut read)
        .collect::<anyhow::Result<_>>()?;
    Ok(Page {
        name: raw.name,
        keys,
    })
}

fn line(text: &str, span: Range<usize>) -> usize {
    text[..span.start].matches('\n').count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_go_on_unless_the_settings_say_calm() {
        let page = "[[pages]]\nname = \"a\"\n";
        let calm = |text: &str| Config::parse(text, &[], 9).unwrap().calm_when_busy;
        assert!(!calm(page));
        assert!(calm(&format!("calm_when_busy = true\n{page}")));
    }
    use serde_json::json;

    fn parse(text: &str) -> anyhow::Result<Config> {
        Config::parse(text, &["test.a", "media.play"], 9)
    }

    fn error(text: &str) -> String {
        format!("{:#}", parse(text).unwrap_err())
    }

    #[test]
    fn reads_pages_keys_settings_and_actions() {
        let config = parse(
            r#"
            [[pages]]
            name = "music"
            [[pages.keys]]
            key = 5
            type = "media.play"
            tap = "play_pause"
            triple_tap = "previous"
            settings = { colour = "red", steps = 3 }
            [[pages]]
            "#,
        )
        .unwrap();
        assert_eq!(config.pages.len(), 2);
        assert_eq!(config.pages[0].name, "music");
        let key = &config.pages[0].keys[0];
        assert_eq!(
            (key.button, &*key.module, &*key.key_type),
            (4, "media", "play")
        );
        assert_eq!(key.settings["steps"], json!(3));
        assert_eq!(
            key.actions.get(Gesture::TripleTap),
            Some(&json!("previous"))
        );
        assert_eq!(key.actions.get(Gesture::DoubleTap), None);
        let wanted = Wanted {
            taps: 3,
            long_press: false,
        };
        assert_eq!(key.actions.wanted(), wanted);
    }

    #[test]
    fn an_error_names_the_line() {
        let key = |rest: &str| format!("[[pages]]\n[[pages.keys]]\n{rest}");
        for (text, line, word) in [
            (key("key = 10\ntype = \"test.a\""), "line 3", "key 10"),
            (key("key = 1\ntype = \"tset.a\""), "line 4", "tset"),
            (key("key = 1\ntype = \"test\""), "line 4", "media.play"),
            (
                key("key = 1\ntype = \"test.a\"\ntapp = 1"),
                "line 5",
                "tapp",
            ),
            (key("key = \n"), "line 3", ""),
            (
                key("key = 1\ntype = \"test.a\"\n[[pages.keys]]\nkey = 1\ntype = \"test.a\""),
                "line 6",
                "already",
            ),
        ] {
            let error = error(&text);
            assert!(error.contains(line) && error.contains(word), "{error}");
        }
        assert!(error("").contains("[[pages]]"));
    }
}
