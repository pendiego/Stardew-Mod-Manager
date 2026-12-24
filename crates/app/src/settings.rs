use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub game_dir: Option<PathBuf>,
    pub downloads_dir: Option<PathBuf>,
    /// `pt` or `en`; `None` follows the system.
    pub lang: Option<String>,
    pub show_adult: bool,
    pub muted: bool,
    /// Nothing on the user's Discord profile.
    pub hide_presence: bool,
    /// The onboarding was finished.
    pub onboarded: bool,
}

#[derive(Debug, Clone)]
pub struct Dirs {
    pub config: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    /// `STARDEW_HUB_HOME` holds both when set.
    pub fn find() -> Self {
        if let Some(home) = std::env::var_os("STARDEW_HUB_HOME").map(PathBuf::from) {
            return Self { cache: home.join("cache"), config: home };
        }
        let app = |dir: Option<PathBuf>| dir.unwrap_or_else(std::env::temp_dir).join("StardewModManager");
        Self { config: app(dirs::config_dir()), cache: app(dirs::cache_dir()) }
    }
}

fn file(config: &Path) -> PathBuf {
    config.join("settings.json")
}

impl Settings {
    /// Defaults when the file is missing or damaged.
    pub fn load(config: &Path) -> Self {
        fs::read(file(config)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, config: &Path) -> io::Result<()> {
        fs::create_dir_all(config)?;
        let temp = config.join("settings.json.tmp");
        fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(temp, file(config))
    }

    pub fn downloads(&self) -> PathBuf {
        self.downloads_dir.clone().or_else(dirs::download_dir).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_missing_or_damaged_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let settings =
            Settings { game_dir: Some("D:/x".into()), show_adult: true, onboarded: true, ..Settings::default() };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        fs::write(dir.path().join("settings.json"), r#"{"gameDir":"D:/y","showAdult":true}"#).unwrap();
        let before_onboarding = Settings { game_dir: Some("D:/y".into()), show_adult: true, ..Settings::default() };
        assert_eq!(Settings::load(dir.path()), before_onboarding);
        assert!(!before_onboarding.onboarded);
        fs::write(dir.path().join("settings.json"), "{").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }
}
