//! Assisted Nexus download: waits for the file to land in Downloads.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use crate::Result;

/// The page the user downloads from. `file_id` from `nexus::main_file`.
pub fn page_url(_nexus_id: u32, _file_id: Option<u64>) -> String {
    todo!()
}

#[derive(Debug, Default)]
pub struct Watcher {}

impl Watcher {
    /// Remembers what is already in `downloads`. `downloads_dir_missing` if it is not a folder.
    pub fn add(&mut self, _nexus_id: u32, _downloads: &Path, _now: Instant) -> Result<()> {
        todo!()
    }

    pub fn cancel(&mut self, _nexus_id: u32) {
        todo!()
    }

    /// Nothing pending: the caller stops polling.
    pub fn is_empty(&self) -> bool {
        todo!()
    }

    /// Call once per second. Matched and expired entries leave the pending list.
    pub fn poll(&mut self, _downloads: &Path, _now: Instant) -> Poll {
        todo!()
    }
}

#[derive(Debug, Default)]
pub struct Poll {
    pub ready: Vec<(u32, PathBuf)>,
    pub expired: Vec<u32>,
}
