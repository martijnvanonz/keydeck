//! The modules that are part of this program. A module only knows the messages of the engine.

mod claude;
mod draw;
mod github;
mod launcher;
mod like;
mod media;
mod spotify;
mod test;

use keydeck_engine::StartModule;

pub fn all() -> Vec<StartModule> {
    vec![
        claude::START,
        github::START,
        launcher::START,
        media::START,
        spotify::START,
        test::START,
    ]
}
