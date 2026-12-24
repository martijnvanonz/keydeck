//! The messages of the MX Creative Keypad: Logitech HID++ 2.0. No input or output here,
//! so that tests can check each byte.
//!
//! The image header and the key events are ported from
//! https://github.com/Julusian/node-logitech-mx-creative-console (MIT, see THIRD_PARTY.md).

use crate::{ButtonId, Screen};

pub const VENDOR_ID: u16 = 0x046d;
pub const PRODUCT_ID: u16 = 0xc354;
pub const DISPLAY_ACTIVE: u8 = 0xa0;

const SHORT: u8 = 0x11; // 20 bytes
const LONG: u8 = 0x13; // 32 bytes
const IMAGE: u8 = 0x14; // 4095 bytes
const DEVICE: u8 = 0xff;
const IMAGE_PACKET: usize = 4095;
const IMAGE_DATA: usize = IMAGE_PACKET - 5;
/// The packet number has 4 bits.
const MAX_UPDATE: usize = 15 * IMAGE_DATA;
/// The bytes in front of each picture, and in front of the first one.
const PICTURE_HEADER: usize = 12;
const UPDATE_HEADER: usize = 3;
/// The largest JPEG that fits.
pub const MAX_PICTURE: usize = MAX_UPDATE - PICTURE_HEADER - UPDATE_HEADER;

/// The room that a picture takes in an update of `MAX_PICTURE` bytes.
pub fn room(jpeg: &[u8]) -> usize {
    jpeg.len() + PICTURE_HEADER
}

/// Our mark in each request. The answer has the same mark, so we know it is for us
/// and not for the Logi software (which uses 0x0b and 0x0f). Events have the mark 0.
pub const SOFTWARE_ID: u8 = 0x0d;

pub const FEATURE_DISPLAY: u16 = 0x19a1;
pub const FEATURE_BUTTONS: u16 = 0x1b04;
pub const FEATURE_BRIGHTNESS: u16 = 0x8040;
pub const FEATURE_KEEP_ALIVE: u16 = 0x0008;

const FN_SET_IMAGE: u8 = 2;
const FN_SET_REPORTING: u8 = 3;
const FN_SET_BRIGHTNESS: u8 = 2;
const FN_KEEP_ALIVE: u8 = 1;
/// All flags of a message that fits in one packet: number 1, first, last.
const SINGLE: u8 = 0xe0;

/// The control ids of the two page buttons.
pub const PAGE_BUTTONS: [(u16, ButtonId); 2] = [(0x01a1, 9), (0x01a2, 10)];

/// Where the device keeps each feature. The device tells this: the numbers can change with the firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub display: u8,
    pub buttons: u8,
    pub brightness: u8,
    pub keep_alive: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// The LCD keys that are down now.
    Keys(Vec<ButtonId>),
    /// The page buttons that are down now.
    PageButtons(Vec<ButtonId>),
    /// The display went to another state: `DISPLAY_ACTIVE` while a program keeps it alive,
    /// 0xa1 is the state after the keep-alive ended.
    DisplayState(u8),
    /// The answer to one packet of an update: the packet number (from 1), and how many pictures
    /// this packet completed. The sum for all packets is too low when the screen was still busy
    /// with the update before.
    Shown {
        packet: u8,
        pictures: u8,
    },
    /// An answer to one of our requests.
    Answer {
        feature: u8,
        function: u8,
    },
    /// The device refused one of our requests.
    Refused {
        feature: u8,
        function: u8,
        code: u8,
    },
    Other,
}

fn request(feature: u8, function: u8, params: &[u8]) -> Vec<u8> {
    let mut m = vec![0; 20];
    m[..4].copy_from_slice(&[SHORT, DEVICE, feature, function << 4 | SOFTWARE_ID]);
    m[4..4 + params.len()].copy_from_slice(params);
    m
}

/// Asks for the index of a feature. The keypad has two feature lists: one for short messages,
/// and one for long messages, with only the display in it. Index 0 of each list is the root.
pub fn find_feature(id: u16) -> Vec<u8> {
    let [hi, lo] = id.to_be_bytes();
    if id != FEATURE_DISPLAY {
        return request(0, 0, &[hi, lo]);
    }
    let mut m = vec![0; 32];
    m[..7].copy_from_slice(&[LONG, DEVICE, 0, SOFTWARE_ID, SINGLE, hi, lo]);
    m
}

/// The index in the answer to `find_feature`. None when it is the answer to another question.
/// The index 0 means that the keypad does not have the feature.
pub fn found_feature(id: u16, m: &[u8]) -> Option<u8> {
    let long = id == FEATURE_DISPLAY;
    let head = [if long { LONG } else { SHORT }, DEVICE, 0, SOFTWARE_ID];
    if m.len() < 20 || m[..4] != head {
        return None;
    }
    if !long {
        return Some(m[4]);
    }
    (m[5..7] == id.to_be_bytes()).then_some(m[7])
}

/// Tells the keypad that our program is there. Without a new message in this time,
/// the keypad goes back to its own state. The keypad accepts 500 to 10000 ms.
pub fn keep_alive(features: Features, ms: u16) -> Vec<u8> {
    request(features.keep_alive, FN_KEEP_ALIVE, &ms.to_be_bytes())
}

/// Sends the pushes of a page button to us, and not as a normal key press to the Mac.
pub fn divert(features: Features, control: u16) -> Vec<u8> {
    let [hi, lo] = control.to_be_bytes();
    request(features.buttons, FN_SET_REPORTING, &[hi, lo, 0x03])
}

pub fn brightness(features: Features, percent: u8) -> Vec<u8> {
    // The value 0 resets the device.
    request(
        features.brightness,
        FN_SET_BRIGHTNESS,
        &[0, percent.clamp(1, 100)],
    )
}

/// Makes one update of the screen: all pictures of the message show at the same time.
///
/// The keypad answers each packet, see `Message::Shown`.
pub fn images(features: Features, pictures: &[(Screen, &[u8])]) -> anyhow::Result<Vec<Vec<u8>>> {
    anyhow::ensure!(!pictures.is_empty(), "no pictures");
    // Display 1, show at once (1 = wait for the next message), and the number of pictures.
    let mut body = vec![1, 0, u8::try_from(pictures.len())?];
    for (screen, jpeg) in pictures {
        anyhow::ensure!(!jpeg.is_empty(), "the picture is empty");
        body.push(0); // JPEG
        for value in [screen.x, screen.y, screen.width, screen.height] {
            body.extend(value.to_be_bytes());
        }
        body.extend(&u32::try_from(jpeg.len())?.to_be_bytes()[1..]);
        body.extend(*jpeg);
    }
    anyhow::ensure!(
        body.len() <= MAX_UPDATE,
        "{} bytes is too large for one update",
        body.len()
    );

    let count = body.len().div_ceil(IMAGE_DATA);
    Ok(body
        .chunks(IMAGE_DATA)
        .enumerate()
        .map(|(i, chunk)| {
            let mut p = vec![0; IMAGE_PACKET];
            p[..4].copy_from_slice(&[
                IMAGE,
                DEVICE,
                features.display,
                FN_SET_IMAGE << 4 | SOFTWARE_ID,
            ]);
            p[4] = (i as u8 + 1) | 0x20 | (u8::from(i == 0) << 7) | (u8::from(i + 1 == count) << 6);
            p[5..5 + chunk.len()].copy_from_slice(chunk);
            p
        })
        .collect())
}

pub fn is_image_request(features: Features, feature: u8, function: u8) -> bool {
    feature == features.display && function == FN_SET_IMAGE
}

/// Reads one message.
pub fn parse(features: Features, m: &[u8]) -> Message {
    if m.len() < 7 || !matches!(m[0], SHORT | LONG) || m[1] != DEVICE {
        return Message::Other;
    }
    let (feature, function, software) = (m[2], m[3] >> 4, m[3] & 0x0f);
    if feature == 0xff && m[4] & 0x0f == SOFTWARE_ID {
        return Message::Refused {
            feature: m[3],
            function: m[4] >> 4,
            code: m[5],
        };
    }
    if software == SOFTWARE_ID && m[0] == LONG && is_image_request(features, feature, function) {
        return Message::Shown {
            packet: m[4] & 0x0f,
            pictures: m[6],
        };
    }
    if software == SOFTWARE_ID {
        return Message::Answer { feature, function };
    }
    if m[0] == LONG && feature == features.display && software == 0 && function == 1 {
        return Message::DisplayState(m[5]);
    }
    if software != 0 || function != 0 {
        return Message::Other;
    }
    if m[0] == LONG && feature == features.display && m[5] == 1 {
        let keys = m[6..].iter().take_while(|&&k| k != 0);
        return Message::Keys(keys.filter(|&&k| k <= 9).map(|k| k - 1).collect());
    }
    if m[0] == SHORT && feature == features.buttons {
        let ids = m[4..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return Message::PageButtons(
            ids.take_while(|&id| id != 0)
                .filter_map(|id| PAGE_BUTTONS.iter().find(|b| b.0 == id).map(|b| b.1))
                .collect(),
        );
    }
    Message::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Features = Features {
        display: 2,
        buttons: 0x0b,
        brightness: 0x0f,
        keep_alive: 4,
    };
    const S: Screen = Screen {
        width: 118,
        height: 118,
        x: 23,
        y: 6,
    };

    #[test]
    fn a_small_picture_is_one_packet() {
        let packets = images(F, &[(S, &[7; 100])]).unwrap();
        assert_eq!(packets.len(), 1);
        let p = &packets[0];
        assert_eq!(p.len(), 4095);
        assert_eq!(
            p[..20],
            [0x14, 0xff, 2, 0x2d, 0xe1, 1, 0, 1, 0, 0, 23, 0, 6, 0, 118, 0, 118, 0, 0, 100]
        );
        assert_eq!(p[20..120], [7; 100]);
        assert_eq!(p[120], 0);
    }

    #[test]
    fn many_pictures_go_in_one_update() {
        let a: Vec<u8> = (0..9000u32).map(|i| i as u8).collect();
        let packets = images(F, &[(S, &a), (S, &[9; 10])]).unwrap();
        assert_eq!(
            packets.iter().map(|p| p[4]).collect::<Vec<_>>(),
            [0xa1, 0x22, 0x63]
        );
        let body: Vec<u8> = packets.iter().flat_map(|p| p[5..].to_vec()).collect();
        assert_eq!(body[2], 2);
        assert_eq!(body[15..9015], a);
        assert_eq!(body[9015..9027], [0, 0, 23, 0, 6, 0, 118, 0, 118, 0, 0, 10]);
        assert_eq!(body[9027..9037], [9; 10]);
    }

    #[test]
    fn the_size_limits() {
        assert_eq!(images(F, &[(S, &[1; 4075])]).unwrap().len(), 1);
        assert_eq!(images(F, &[(S, &[1; 4076])]).unwrap().len(), 2);
        assert_eq!(images(F, &[(S, &vec![1; MAX_PICTURE])]).unwrap().len(), 15);
        assert!(images(F, &[(S, &vec![1; MAX_PICTURE + 1])]).is_err());
        assert!(images(F, &[(S, &[])]).is_err());
        assert!(images(F, &[]).is_err());
    }

    #[test]
    fn reads_pushes() {
        let mut m = vec![0; 32];
        m[..8].copy_from_slice(&[0x13, 0xff, 2, 0, 0, 1, 1, 9]);
        assert_eq!(parse(F, &m), Message::Keys(vec![0, 8]));
        let mut m = vec![0; 20];
        m[..6].copy_from_slice(&[0x11, 0xff, 0x0b, 0, 0x01, 0xa2]);
        assert_eq!(parse(F, &m), Message::PageButtons(vec![10]));
        m[4..6].fill(0);
        assert_eq!(parse(F, &m), Message::PageButtons(vec![]));
    }

    #[test]
    fn separates_our_answers_from_those_of_logi() {
        let mut m = vec![0; 20];
        m[..5].copy_from_slice(&[0x11, 0xff, 2, 0x2b, 0]);
        assert_eq!(parse(F, &m), Message::Other);
        m[3] = 0x2d;
        assert!(matches!(
            parse(F, &m),
            Message::Answer {
                feature: 2,
                function: 2
            }
        ));
        m[..6].copy_from_slice(&[0x11, 0xff, 0xff, 2, 0x2d, 5]);
        assert_eq!(
            parse(F, &m),
            Message::Refused {
                feature: 2,
                function: 2,
                code: 5
            }
        );
    }

    #[test]
    fn reads_real_answers() {
        // Recorded from the keypad.
        let mut m = vec![0; 32];
        m[..7].copy_from_slice(&[0x13, 0xff, 2, 0x2d, 0xc2, 0, 7]);
        assert_eq!(
            parse(F, &m),
            Message::Shown {
                packet: 2,
                pictures: 7
            }
        );
        m[4..7].copy_from_slice(&[0xc6, 0xfb, 3]);
        assert_eq!(
            parse(F, &m),
            Message::Shown {
                packet: 6,
                pictures: 3
            }
        );
        let mut m = vec![0; 20];
        m[..5].copy_from_slice(&[0x11, 0xff, 0, 0x0d, 0x0b]);
        assert_eq!(found_feature(FEATURE_BUTTONS, &m), Some(0x0b));
        assert_eq!(found_feature(FEATURE_DISPLAY, &m), None);
        let mut m = vec![0; 32];
        m[..8].copy_from_slice(&[0x13, 0xff, 0, 0x0d, 0xc0, 0x19, 0xa1, 2]);
        assert_eq!(found_feature(FEATURE_DISPLAY, &m), Some(2));
        m[..8].copy_from_slice(&[0x13, 0xff, 2, 0x10, 0xc0, 0xa1, 0, 0]);
        assert_eq!(parse(F, &m), Message::DisplayState(0xa1));
    }
}
