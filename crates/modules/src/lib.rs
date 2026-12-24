//! The modules that are part of this program. A module only knows the messages of the engine.

mod draw;
mod launcher;
mod media;
mod test;

use keydeck_engine::StartModule;

pub fn all() -> Vec<StartModule> {
    vec![launcher::START, media::START, test::START]
}
