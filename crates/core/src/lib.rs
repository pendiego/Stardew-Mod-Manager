//! UI-free logic of Stardew Mod Manager. Also built on Linux by the indexer workflow.

pub mod error;
pub mod game;
pub mod index;
pub mod install;
pub mod manifest;
pub mod mods;
pub mod net;
pub mod nexus;
pub mod smapi;
pub mod sound;
pub mod steam;
pub mod update;
pub mod version;
pub mod watch;
pub mod xnb;

pub use error::{Error, Result};
