//! What a module sends to show on a key: plain data that can become JSON.

use serde::{Deserialize, Serialize};

/// One picture that does not move.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Still {
    /// SVG text. It is scaled to the full key.
    Svg(String),
    /// The bytes of a PNG or JPEG file, as base64 in JSON. It fills the full key; what is too much is cut off.
    #[serde(with = "as_base64")]
    Image(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Frame {
    pub picture: Still,
    pub millis: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Still(Still),
    /// Pictures that repeat without end.
    Animation {
        frames: Vec<Frame>,
        /// The picture for calm mode. Without it, calm mode shows the first frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        calm: Option<Still>,
        /// True: the first frame shows first. False: it moves together with all other animations.
        #[serde(default)]
        restart: bool,
    },
}

impl Source {
    /// All its pictures, without the times.
    pub fn into_stills(self) -> impl Iterator<Item = Still> {
        let (frames, still) = match self {
            Source::Still(still) => (Vec::new(), Some(still)),
            Source::Animation { frames, calm, .. } => (frames, calm),
        };
        frames.into_iter().map(|f| f.picture).chain(still)
    }

    pub fn svg(text: impl Into<String>) -> Self {
        Self::Still(Still::Svg(text.into()))
    }
}

mod as_base64 {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(d)?)
            .map_err(serde::de::Error::custom)
    }
}
