//! `keydeck mcp`: an AI such as Claude Code can see and change the deck.
//!
//! The Model Context Protocol on standard input and output: one JSON-RPC message on each line. It
//! speaks the versions with an `initialize` message; newer clients fall back to that. The program
//! with the keypad sees that the settings file changed, and loads it.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use base64::{engine::general_purpose::STANDARD, Engine};
use keydeck_device::fake::FakeSurface;
use keydeck_engine::Config;
use serde_json::{json, Map, Value};

use crate::deck::{self, Deck};

const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const EXAMPLE: &str = include_str!("../../../config.example.toml");
const INSTRUCTIONS: &str = "keydeck is the software of the user's keypad: 9 keys with a screen, numbered 1 to 9 from the top left to the bottom right, on one or more pages. Call show_deck first: it gives the settings, all key types, and with a page number a picture. After each change the keypad shows it at once, and you get a picture of the page: look at it, and correct what is not good. A key that opens an app, a file or a web page is launcher.open. For its icon, save an SVG file with fine lines and stroke=\"currentColor\" (for example of the Hugeicons set) in ~/.config/keydeck/icons/, so that it fits the other keys. Do not replace a key that is in use, unless the user asked for that.";

pub fn serve(settings: &Path) -> anyhow::Result<()> {
    let deck = Deck::new(settings);
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = answer(&line, |name, given| call(&deck, name, given)) {
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// What a tool gives back: a text, and if wanted a PNG picture.
type Result = anyhow::Result<(String, Option<Vec<u8>>)>;

/// None for a message that wants no answer.
fn answer(line: &str, call: impl FnOnce(&str, &Map<String, Value>) -> Result) -> Option<Value> {
    let fault = |id: Value, code: i32, message: &str| {
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
    };
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return fault(Value::Null, -32700, "this is no JSON");
    };
    let id = message.get("id")?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let wanted = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == wanted);
            json!({
                "protocolVersion": version.unwrap_or(&VERSIONS[0]),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "keydeck", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let empty = Map::new();
            let given = params["arguments"].as_object().unwrap_or(&empty);
            let result = call(params["name"].as_str().unwrap_or_default(), given);
            let wrong = result.is_err();
            let (text, picture) = result.unwrap_or_else(|e| (format!("{e:#}"), None));
            let mut content = vec![json!({ "type": "text", "text": text })];
            if let Some(png) = picture {
                let data = STANDARD.encode(png);
                content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
            }
            json!({ "content": content, "isError": wrong })
        }
        _ => return fault(id, -32601, "keydeck does not know this method"),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Value {
    let page =
        json!({ "type": "integer", "minimum": 1, "description": "The number of the page, from 1" });
    let key = json!({ "type": "integer", "minimum": 1, "maximum": 9, "description": "1 is top left, 9 is bottom right" });
    let action = |when: &str| json!({ "description": format!("The action of {when}, if the type has actions") });
    let tool = |name: &str, about: &str, fields: Value, needed: Value| {
        json!({ "name": name, "description": about, "inputSchema": {
            "type": "object", "properties": fields, "required": needed, "additionalProperties": false,
        } })
    };
    json!([
        tool("show_deck", "Gives the settings file and all key types with their settings. With a page, also a picture of that page.",
            json!({ "page": page }), json!([])),
        tool("set_key", "Puts a key on a page, or replaces the key that is there completely. Gives a picture of the page.",
            json!({
                "page": page, "key": key,
                "type": { "type": "string", "description": "For example launcher.open; show_deck has them all" },
                "settings": { "type": "object", "description": "The settings of this type" },
                "tap": action("one push"), "double_tap": action("two pushes"),
                "triple_tap": action("three pushes"), "long_press": action("a long push"),
            }), json!(["page", "key", "type"])),
        tool("remove_key", "Makes a key empty. Gives a picture of the page.",
            json!({ "page": page, "key": key }), json!(["page", "key"])),
        tool("add_page", "Adds an empty page at the end. Gives its number.",
            json!({ "name": { "type": "string" } }), json!(["name"])),
        tool("remove_page", "Removes a page with all its keys.",
            json!({ "page": page }), json!(["page"])),
        tool("undo", "Takes back the last change of these tools. A second time does it again.",
            json!({}), json!([])),
    ])
}

fn call(deck: &Deck, name: &str, given: &Map<String, Value>) -> Result {
    let number = |name: &str| given.get(name).and_then(Value::as_i64);
    let page = || {
        let page = number("page").and_then(|p| usize::try_from(p).ok());
        page.context("give the number of the page")
    };
    let key = || number("key").context("give the number of the key, 1 to 9");
    let check = |text: &str| crate::parse(text).map(drop);
    match name {
        "show_deck" => {
            let text = format!(
                "The settings file:\n\n{}\n\nThe key types:\n\n{}",
                deck.text()?,
                key_types()
            );
            let picture = given.contains_key("page").then(|| picture(deck, page()?));
            Ok((text, picture.transpose()?))
        }
        "set_key" => {
            let (page, key) = (page()?, key()?);
            deck.change(|d| deck::set_key(d, page, key, given), check)?;
            let text = format!("Key {key} of page {page} is set.");
            Ok((text, Some(picture(deck, page)?)))
        }
        "remove_key" => {
            let (page, key) = (page()?, key()?);
            deck.change(|d| deck::remove_key(d, page, key), check)?;
            let text = format!("Key {key} of page {page} is empty.");
            Ok((text, Some(picture(deck, page)?)))
        }
        "add_page" => {
            let name = given.get("name").and_then(Value::as_str);
            let name = name.context("give the name of the page")?;
            deck.change(|d| deck::add_page(d, name), check)?;
            let count = crate::parse(&deck.text()?)?.0.pages.len();
            Ok((format!("The new page is page {count}."), None))
        }
        "remove_page" => {
            let page = page()?;
            deck.change(|d| deck::remove_page(d, page), check)?;
            Ok((format!("Page {page} is removed."), None))
        }
        "undo" => {
            deck.undo(check)?;
            Ok(("The last change is taken back.".into(), None))
        }
        _ => anyhow::bail!("there is no tool {name}"),
    }
}

/// The start of the example settings explains all types.
fn key_types() -> String {
    let lines = EXAMPLE.lines().take_while(|l| l.starts_with('#'));
    lines
        .map(|l| l.trim_start_matches('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The page as it is on the keypad, without the keypad.
fn picture(deck: &Deck, page: usize) -> anyhow::Result<Vec<u8>> {
    let (mut config, modules): (Config, _) = crate::parse(&deck.text()?)?;
    let count = config.pages.len();
    anyhow::ensure!(
        (1..=count).contains(&page),
        "page {page} does not exist, there are {count}"
    );
    config.pages = vec![config.pages.swap_remove(page - 1)];
    let (surface, keypad) = FakeSurface::mx_keypad();
    let engine = keydeck_engine::start(Box::new(surface), config, modules)?;
    // Spotify and iTerm need some time to answer.
    std::thread::sleep(Duration::from_secs(2));
    let file = std::env::temp_dir().join(format!("keydeck-page-{}.png", std::process::id()));
    keypad.save_png(&file)?;
    engine.stop()?;
    let png = std::fs::read(&file)?;
    let _ = std::fs::remove_file(file);
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(message: Value) -> Option<Value> {
        answer(&message.to_string(), |name, _| match name {
            "good" => Ok(("done".into(), Some(vec![1, 2, 3]))),
            _ => anyhow::bail!("no such tool"),
        })
    }

    #[test]
    fn it_speaks_the_protocol() {
        let start = |version: &str| {
            let params = json!({ "protocolVersion": version });
            ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params }))
                .unwrap()["result"]["protocolVersion"]
                .clone()
        };
        assert_eq!(start("2025-06-18"), "2025-06-18");
        assert_eq!(start("1999-01-01"), VERSIONS[0]);
        let method = |m: &str| json!({ "jsonrpc": "2.0", "id": "a", "method": m });
        assert_eq!(
            ask(method("server/discover")).unwrap()["error"]["code"],
            -32601
        );
        let list = ask(method("tools/list")).unwrap();
        assert_eq!(list["id"], "a");
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 6);
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(ask(note), None);
        assert_eq!(
            answer("{", |_, _| unreachable!()).unwrap()["error"]["code"],
            -32700
        );
    }

    #[test]
    fn a_tool_gives_a_text_a_picture_or_a_fault() {
        let tool = |name: &str| {
            let params = json!({ "name": name, "arguments": {} });
            ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params }))
                .unwrap()["result"]
                .clone()
        };
        let good = tool("good");
        assert_eq!(good["isError"], false);
        assert_eq!(good["content"][1]["data"], "AQID");
        let bad = tool("bad");
        assert_eq!(bad["isError"], true);
        assert_eq!(bad["content"][0]["text"], "no such tool");
    }

    #[test]
    fn the_explanation_has_all_key_types() {
        let text = key_types();
        for module in keydeck_modules::all().iter().filter(|m| m.name != "test") {
            for name in module.types {
                assert!(text.contains(name), "{name} is not explained");
            }
        }
    }
}
