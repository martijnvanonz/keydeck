//! Changes the settings file for an AI. The comments and all other keys stay as they are, a wrong
//! change is never saved, and the file before the last change stays next to it for `undo`.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::{Map, Value};
use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table};

const GESTURES: [&str; 4] = ["tap", "double_tap", "triple_tap", "long_press"];

pub struct Deck {
    path: PathBuf,
}

impl Deck {
    pub fn new(path: &Path) -> Self {
        // The file can be a link. Then the link must stay.
        let path = path.canonicalize().unwrap_or_else(|_| path.into());
        Self { path }
    }

    pub fn text(&self) -> anyhow::Result<String> {
        std::fs::read_to_string(&self.path)
            .with_context(|| format!("cannot read {}", self.path.display()))
    }

    /// Does the change, and saves it only when `check` finds no fault in the new text.
    pub fn change(
        &self,
        change: impl FnOnce(&mut DocumentMut) -> anyhow::Result<()>,
        check: impl FnOnce(&str) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let old = self.text()?;
        let mut document: DocumentMut = old.parse().context("the settings file has an error")?;
        change(&mut document)?;
        let new = document.to_string();
        check(&new)?;
        save(&self.before(), &old)?;
        save(&self.path, &new)
    }

    /// Puts the file back as it was before the last change. A second time does the change again.
    pub fn undo(&self, check: impl FnOnce(&str) -> anyhow::Result<()>) -> anyhow::Result<()> {
        let before =
            std::fs::read_to_string(self.before()).context("there is no change to undo")?;
        check(&before)?;
        let now = self.text()?;
        save(&self.path, &before)?;
        save(&self.before(), &now)
    }

    fn before(&self) -> PathBuf {
        self.path.with_extension("toml.before")
    }
}

/// First complete and then in its place, so that nobody reads half a file.
fn save(path: &Path, text: &str) -> anyhow::Result<()> {
    let write = || -> std::io::Result<()> {
        let new = path.with_extension("new");
        let mut file = std::fs::File::create(&new)?;
        if let Ok(old) = path.metadata() {
            file.set_permissions(old.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        std::fs::rename(new, path)
    };
    write().with_context(|| format!("cannot save {}", path.display()))
}

/// `page` counts from 1. `key` has `type`, and if wanted `settings` and the gestures.
pub fn set_key(
    document: &mut DocumentMut,
    page: usize,
    number: i64,
    key: &Map<String, Value>,
) -> anyhow::Result<()> {
    let keys = keys(document, page)?;
    let place = match place(keys, number) {
        Some(place) => place,
        None => {
            let mut table = Table::new();
            table["key"] = toml_edit::value(number);
            keys.push(table);
            keys.len() - 1
        }
    };
    let table = keys.get_mut(place).context("the key is gone")?;
    for name in ["type", "settings"].into_iter().chain(GESTURES) {
        match key.get(name) {
            None | Some(Value::Null) => {
                table.remove(name);
            }
            Some(Value::Object(map)) if map.is_empty() => {
                table.remove(name);
            }
            Some(new) => {
                table.insert(name, Item::Value(to_toml(new)?));
            }
        }
    }
    Ok(())
}

pub fn remove_key(document: &mut DocumentMut, page: usize, number: i64) -> anyhow::Result<()> {
    let keys = keys(document, page)?;
    let place = place(keys, number).with_context(|| format!("key {number} is empty already"))?;
    keys.remove(place);
    Ok(())
}

pub fn add_page(document: &mut DocumentMut, name: &str) -> anyhow::Result<()> {
    let mut page = Table::new();
    page["name"] = toml_edit::value(name);
    page.decor_mut().set_prefix("\n");
    pages(document)?.push(page);
    Ok(())
}

pub fn remove_page(document: &mut DocumentMut, page: usize) -> anyhow::Result<()> {
    let pages = pages(document)?;
    anyhow::ensure!(
        (1..=pages.len()).contains(&page),
        no_page(page, pages.len())
    );
    pages.remove(page - 1);
    Ok(())
}

fn no_page(page: usize, count: usize) -> String {
    format!("page {page} does not exist, there are {count}")
}

fn pages(document: &mut DocumentMut) -> anyhow::Result<&mut ArrayOfTables> {
    let pages = document
        .entry("pages")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    pages
        .as_array_of_tables_mut()
        .context("the pages must be written as [[pages]]")
}

fn keys(document: &mut DocumentMut, page: usize) -> anyhow::Result<&mut ArrayOfTables> {
    let pages = pages(document)?;
    let count = pages.len();
    let table = page.checked_sub(1).and_then(|p| pages.get_mut(p));
    let keys = table
        .with_context(|| no_page(page, count))?
        .entry("keys")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    keys.as_array_of_tables_mut()
        .context("the keys must be written as [[pages.keys]]")
}

fn place(keys: &ArrayOfTables, number: i64) -> Option<usize> {
    let is = |t: &Table| t.get("key").and_then(Item::as_integer) == Some(number);
    keys.iter().position(is)
}

fn to_toml(value: &Value) -> anyhow::Result<toml_edit::Value> {
    Ok(match value {
        Value::Null => anyhow::bail!("null has no meaning in the settings"),
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(n), _) => n.into(),
            (_, Some(n)) => n.into(),
            _ => anyhow::bail!("{n} is too large"),
        },
        Value::String(s) => s.into(),
        Value::Array(list) => {
            let list = list.iter().map(to_toml);
            toml_edit::Value::Array(list.collect::<anyhow::Result<_>>()?)
        }
        Value::Object(map) => {
            let mut table = InlineTable::new();
            for (name, value) in map {
                table.insert(name, to_toml(value)?);
            }
            table.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEXT: &str = r#"# my deck
[[pages]]
name = "one" # first

# the sound
[[pages.keys]]
key = 1
type = "media.mute"

[[pages.keys]]
key = 2 # stays
type = "launcher.open"
settings = { open = "Mail" }
tap = "x"

[[pages]]
name = "two"

[[pages.keys]]
key = 1
type = "media.next"
"#;

    fn edit(change: impl FnOnce(&mut DocumentMut) -> anyhow::Result<()>) -> String {
        let mut document = TEXT.parse().unwrap();
        change(&mut document).unwrap();
        document.to_string()
    }

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_change_keeps_everything_else() {
        let key =
            map(json!({ "type": "launcher.open", "settings": { "open": "Notes", "zoom": 1.2 } }));
        let new = edit(|d| set_key(d, 1, 2, &key));
        let expected = TEXT
            .replace(r#"{ open = "Mail" }"#, r#"{ open = "Notes", zoom = 1.2 }"#)
            .replace("tap = \"x\"\n", "");
        assert_eq!(new, expected);
    }

    #[test]
    fn a_new_key_goes_to_its_own_page() {
        let new = edit(|d| set_key(d, 1, 5, &map(json!({ "type": "media.next" }))));
        let page_two = new.find("name = \"two\"").unwrap();
        assert!(new.find("key = 5").unwrap() < page_two, "{new}");
        assert!(new.contains("# the sound") && new.contains("# stays"));
        assert!(new.parse::<DocumentMut>().is_ok());
    }

    #[test]
    fn pages_and_keys_come_and_go() {
        let new = edit(|d| {
            add_page(d, "three")?;
            set_key(d, 3, 9, &map(json!({ "type": "media.mute" })))?;
            remove_key(d, 1, 2)?;
            remove_page(d, 2)
        });
        let pages: toml_edit::DocumentMut = new.parse().unwrap();
        let pages = pages["pages"].as_array_of_tables().unwrap();
        assert_eq!(pages.len(), 2, "{new}");
        assert_eq!(pages.get(1).unwrap()["name"].as_str(), Some("three"));
        let mut document: DocumentMut = TEXT.parse().unwrap();
        assert!(remove_key(&mut document, 1, 7).is_err());
        assert!(remove_page(&mut document, 0).is_err());
        assert!(set_key(&mut document, 3, 1, &Map::new()).is_err());
    }

    #[test]
    fn a_wrong_change_is_not_saved_and_undo_goes_back() {
        let folder = std::env::temp_dir().join(format!("keydeck-deck-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("config.toml");
        std::fs::write(&file, TEXT).unwrap();
        let deck = Deck::new(&file);
        let ok = |_: &str| Ok(());
        assert!(deck.undo(ok).is_err());
        let wrong = deck.change(|d| add_page(d, "x"), |_| anyhow::bail!("wrong"));
        assert!(wrong.is_err());
        assert_eq!(deck.text().unwrap(), TEXT);
        deck.change(|d| remove_page(d, 1), ok).unwrap();
        assert!(!deck.text().unwrap().contains("media.mute"));
        deck.undo(ok).unwrap();
        assert_eq!(deck.text().unwrap(), TEXT);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
