//! The engine: pages, settings, gestures, the frame clock and calm mode.
//!
//! `core` decides everything and has no threads and no clock of its own. `run` connects it to
//! the surface, the drawing thread and the modules.

pub mod config;
pub mod core;
pub mod gesture;
pub mod message;
pub mod run;

pub use config::Config;
pub use run::{start, Outbox, Running, StartModule};
