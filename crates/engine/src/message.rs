//! The messages between the engine and the modules. All are plain data that can become JSON,
//! so that a module can later be a separate program.

use keydeck_render::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::gesture::Gesture;

/// One key in the settings file. A module knows this number, and never the place of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Instance(pub u32);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case")]
pub enum ToModule {
    /// Comes one time for each key of the settings, before the first page appears. The module can
    /// send a picture already, so that the page of the key is ready when it opens.
    Exists {
        instance: Instance,
        key_type: String,
        settings: Map<String, Value>,
    },
    /// The key is on the screen now.
    Appeared {
        instance: Instance,
        /// The part of the type after the dot: `play` for `media.play`.
        key_type: String,
        settings: Map<String, Value>,
        width: u16,
        height: u16,
    },
    /// The key is not on the screen any more. The module must stop its work for it, or do only a
    /// little to keep its picture ready.
    Disappeared {
        instance: Instance,
    },
    Down {
        instance: Instance,
    },
    Up {
        instance: Instance,
    },
    Gesture {
        instance: Instance,
        gesture: Gesture,
        /// The action of this gesture from the settings file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case")]
pub enum FromModule {
    SetPicture {
        instance: Instance,
        picture: Source,
    },
    /// Draws the pictures when there is time, and does not show them. A `SetPicture` with the same
    /// pictures is then ready at once.
    Prepare {
        instance: Instance,
        picture: Source,
    },
    /// Shows a list over the full screen, in place of the page of this key. The engine adds a
    /// "back" key, and a "more" key for a long list. Each item becomes an instance of the same
    /// module, with its own `Appeared`. The instance ends when the list closes.
    OpenList {
        instance: Instance,
        items: Vec<ListItem>,
    },
    /// Goes back to the page. The instance is the key that opened the list.
    CloseList {
        instance: Instance,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListItem {
    pub key_type: String,
    #[serde(default)]
    pub settings: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_messages_survive_json() {
        let instance = Instance(7);
        let all = [
            ToModule::Exists {
                instance,
                key_type: "play".into(),
                settings: Map::new(),
            },
            ToModule::Appeared {
                instance,
                key_type: "play".into(),
                settings: Map::from_iter([("a".to_string(), json!([1, "x"]))]),
                width: 118,
                height: 118,
            },
            ToModule::Disappeared { instance },
            ToModule::Down { instance },
            ToModule::Up { instance },
            ToModule::Gesture {
                instance,
                gesture: Gesture::DoubleTap,
                action: Some(json!("next")),
            },
            ToModule::Gesture {
                instance,
                gesture: Gesture::Tap,
                action: None,
            },
        ];
        for message in all {
            let text = serde_json::to_string(&message).unwrap();
            assert_eq!(serde_json::from_str::<ToModule>(&text).unwrap(), message);
        }
        let message = FromModule::SetPicture {
            instance,
            picture: Source::svg("<svg/>"),
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value,
            json!({"message": "set_picture", "instance": 7, "picture": {"still": {"svg": "<svg/>"}}})
        );
        assert_eq!(
            serde_json::from_value::<FromModule>(value).unwrap(),
            message
        );
        let item = ListItem {
            key_type: "a".into(),
            settings: Map::new(),
        };
        for message in [
            FromModule::OpenList {
                instance,
                items: vec![item],
            },
            FromModule::CloseList { instance },
            FromModule::Prepare {
                instance,
                picture: Source::svg("<svg/>"),
            },
        ] {
            let text = serde_json::to_string(&message).unwrap();
            assert_eq!(serde_json::from_str::<FromModule>(&text).unwrap(), message);
        }
    }
}
