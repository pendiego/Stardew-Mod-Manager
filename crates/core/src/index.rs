//! The published mod index: SMAPI compatibility list plus GitHub releases.

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, manifest::Dependency, net, version};

pub const SCHEMA: u32 = 1;
pub const REPO: &str = "pendiego/Stardew-Mod-Manager";
const FILE: &str = "index.json";
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

pub fn index_url() -> String {
    format!("https://github.com/{REPO}/releases/download/index/{FILE}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub schema: u32,
    /// Unix seconds.
    pub generated_at: u64,
    pub smapi: Package,
    pub mods: Vec<ModInfo>,
    pub releases: Vec<Release>,
}

/// A file to download: the SMAPI installer or a new build of this app.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Package {
    pub version: String,
    pub url: String,
    pub size: u64,
    /// Hex, without the `sha256:` prefix.
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModInfo {
    pub ids: Vec<String>,
    pub name: String,
    pub author: String,
    pub nexus: Option<u32>,
    pub github: Option<String>,
    pub status: Compat,
    pub summary: Option<String>,
    pub broke_in: Option<String>,
    pub unofficial: Option<Unofficial>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unofficial {
    pub version: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Compat {
    Ok,
    Optional,
    Unofficial,
    Workaround,
    Broken,
    Abandoned,
    Obsolete,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub version: String,
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub url: String,
    pub size: u64,
    /// Hex, without the `sha256:` prefix.
    pub sha256: Option<String>,
    pub published: String,
    pub nexus: Option<u32>,
    /// Includes `content_pack_for`.
    pub dependencies: Vec<Dependency>,
    pub min_smapi: Option<String>,
}

impl Index {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let index: Self = serde_json::from_slice(bytes).map_err(|e| Error::new("io", e.to_string()))?;
        if index.schema != SCHEMA {
            return Err(Error::new("io", format!("index schema {}", index.schema)));
        }
        Ok(index)
    }

    /// The newer of the embedded copy and `<cache>/index.json`.
    pub fn load(embedded: &[u8], cache_dir: &Path) -> Result<Self> {
        let cached = fs::read(cache_dir.join(FILE)).ok().and_then(|b| Self::parse(&b).ok());
        match (Self::parse(embedded), cached) {
            (Ok(a), Some(b)) => Ok(if b.generated_at > a.generated_at { b } else { a }),
            (Ok(a), None) => Ok(a),
            (Err(_), Some(b)) => Ok(b),
            (Err(e), None) => Err(e),
        }
    }

    pub fn stale(&self) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        now.as_secs().saturating_sub(self.generated_at) > MAX_AGE.as_secs()
    }

    /// Downloads the published index into the cache. Callers keep the current one on any error.
    pub fn refresh(cache_dir: &Path) -> Result<Self> {
        let bytes = net::get_bytes(&index_url(), &[])?;
        let index = Self::parse(&bytes)?;
        fs::create_dir_all(cache_dir)?;
        let tmp = cache_dir.join("index.json.tmp");
        fs::write(&tmp, &bytes)?;
        fs::rename(tmp, cache_dir.join(FILE))?;
        Ok(index)
    }

    pub fn info(&self, id: &str) -> Option<&ModInfo> {
        self.mods.iter().find(|m| m.ids.iter().any(|i| i.eq_ignore_ascii_case(id)))
    }

    pub fn release(&self, id: &str) -> Option<&Release> {
        self.releases.iter().find(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// Whether one click may install it: compatible, unlisted, or newer than the unofficial fix.
    pub fn installable(&self, release: &Release) -> bool {
        self.info(&release.id).is_none_or(|info| match info.status {
            Compat::Ok | Compat::Optional | Compat::Unknown => true,
            Compat::Unofficial => {
                info.unofficial.as_ref().is_some_and(|u| version::newer(&release.version, &u.version))
            }
            Compat::Workaround | Compat::Broken | Compat::Abandoned | Compat::Obsolete => false,
        })
    }
}
