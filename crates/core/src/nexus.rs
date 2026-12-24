//! Public Nexus Mods GraphQL API (no login). Every failure is `nexus_unavailable`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Downloads,
    Updated,
    Created,
    Endorsements,
    Name,
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub search: String,
    /// English category name.
    pub category: Option<String>,
    pub sort: Sort,
    pub offset: u32,
    pub adult: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NexusMod {
    pub id: u32,
    pub name: String,
    pub summary: String,
    pub author: String,
    pub version: String,
    pub category: String,
    pub thumbnail: Option<String>,
    pub downloads: u64,
    pub endorsements: u64,
    /// ISO 8601, so it sorts as text.
    pub updated_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct Detail {
    /// Plain text.
    pub description: String,
    pub picture_url: Option<String>,
}

/// One page of 40 mods and the total number of matches.
pub fn list(_query: &Query) -> Result<(Vec<NexusMod>, u32)> {
    todo!()
}

/// Missing mods are absent from the result.
pub fn by_ids(_ids: &[u32]) -> Result<Vec<NexusMod>> {
    todo!()
}

/// `by_ids` cached for 24 h in `<cache>/nexus-meta.json`.
pub fn cached_metadata(_cache_dir: &Path, _ids: &[u32]) -> Result<Vec<NexusMod>> {
    todo!()
}

pub fn detail(_id: u32) -> Result<Detail> {
    todo!()
}

/// File ID of the main download.
pub fn main_file(_id: u32) -> Result<Option<u64>> {
    todo!()
}
