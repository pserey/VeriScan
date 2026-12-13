//! App preferences stored as JSON in the user's configuration directory.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::export::ExportSettings;
use crate::scanner::DeviceSummary;

/// Identifies a scanner across sessions. USB names change when the device is
/// replugged, so vendor and model are kept as a fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRef {
    pub name: String,
    pub vendor: String,
    pub model: String,
}

impl DeviceRef {
    pub fn of(device: &DeviceSummary) -> Self {
        Self {
            name: device.name.clone(),
            vendor: device.vendor.clone(),
            model: device.model.clone(),
        }
    }

    /// The key for per-device settings.
    pub fn key(&self) -> String {
        format!("{} {}", self.vendor, self.model)
    }

    /// The device this refers to: the same name, or else the only device with
    /// the same vendor and model.
    pub fn find_in<'a>(&self, devices: &'a [DeviceSummary]) -> Option<&'a DeviceSummary> {
        if let Some(device) = devices.iter().find(|d| d.name == self.name) {
            return Some(device);
        }
        let mut same_model = devices
            .iter()
            .filter(|d| d.vendor == self.vendor && d.model == self.model);
        match (same_model.next(), same_model.next()) {
            (Some(device), None) => Some(device),
            _ => None,
        }
    }
}

/// The last valid Input selection for one device and source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputPrefs {
    pub mode: Option<String>,
    pub resolution: Option<f64>,
    pub depth: Option<u32>,
}

/// Interface colour theme: Darkroom (dark, default) or Flatbed (light).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: ThemeMode,
    pub last_device: Option<DeviceRef>,
    /// Device key → source → Input selection.
    pub inputs: BTreeMap<String, BTreeMap<String, InputPrefs>>,
    pub base_folder: Option<PathBuf>,
    /// Named export settings, in creation order.
    pub profiles: Vec<ExportProfile>,
}

/// Named export settings. The base folder is not part of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportProfile {
    /// Stable across renames.
    pub id: String,
    pub name: String,
    pub settings: ExportSettings,
}

impl Prefs {
    pub fn input(&self, device_key: &str, source: &str) -> Option<&InputPrefs> {
        self.inputs.get(device_key)?.get(source)
    }

    /// Records an Input selection; returns whether anything changed.
    pub fn remember_input(&mut self, device_key: &str, source: &str, input: InputPrefs) -> bool {
        let slot = self
            .inputs
            .entry(device_key.to_owned())
            .or_default()
            .entry(source.to_owned())
            .or_default();
        if *slot == input {
            return false;
        }
        *slot = input;
        true
    }

    pub fn profile(&self, id: &str) -> Option<&ExportProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    fn check_profile_name(&self, name: &str, except: Option<&str>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Enter a profile name.".into());
        }
        if self
            .profiles
            .iter()
            .any(|p| Some(p.id.as_str()) != except && p.name.eq_ignore_ascii_case(name))
        {
            return Err(format!(
                "A profile named \u{201c}{name}\u{201d} already exists."
            ));
        }
        Ok(name.to_owned())
    }

    /// Saves `settings` as a new profile and returns its ID.
    pub fn add_profile(&mut self, name: &str, settings: ExportSettings) -> Result<String, String> {
        let name = self.check_profile_name(name, None)?;
        settings.validate()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = (0u32..)
            .map(|n| format!("profile-{stamp:x}-{n}"))
            .find(|id| self.profile(id).is_none())
            .expect("an unused id");
        self.profiles.push(ExportProfile {
            id: id.clone(),
            name,
            settings,
        });
        Ok(id)
    }

    pub fn update_profile(&mut self, id: &str, settings: ExportSettings) -> Result<(), String> {
        settings.validate()?;
        let profile = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or("That profile no longer exists.")?;
        profile.settings = settings;
        Ok(())
    }

    pub fn rename_profile(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = self.check_profile_name(name, Some(id))?;
        let profile = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or("That profile no longer exists.")?;
        profile.name = name;
        Ok(())
    }

    pub fn delete_profile(&mut self, id: &str) -> bool {
        let before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        self.profiles.len() != before
    }

    /// Loads preferences; a missing or unreadable file gives the defaults.
    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Saves atomically: writes a temporary file, then renames it.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let staging = path.with_extension("json.partial");
        fs::write(&staging, json)?;
        fs::rename(&staging, path)
    }
}

/// `$XDG_CONFIG_HOME/veriscan/settings.json`, or `~/.config/...`.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("veriscan").join("settings.json"))
}

/// `$XDG_PICTURES_DIR`-style default export folder: `~/Pictures/VeriScan`.
pub fn default_base_folder() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Pictures")
        .join("VeriScan")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{Format, Naming, Scope};

    fn device(name: &str, model: &str) -> DeviceSummary {
        DeviceSummary {
            name: name.into(),
            vendor: "Example".into(),
            model: model.into(),
            kind: "flatbed scanner".into(),
        }
    }

    #[test]
    fn workspace_last_device_matches_unambiguously() {
        let saved = DeviceRef::of(&device("example:libusb:001:098", "Scan 100"));
        let replugged = [
            device("example:libusb:001:101", "Scan 100"),
            device("test:0", "x"),
        ];
        assert_eq!(
            saved.find_in(&replugged).unwrap().name,
            "example:libusb:001:101"
        );
        let two = [device("a", "Scan 100"), device("b", "Scan 100")];
        assert!(saved.find_in(&two).is_none(), "ambiguous");
        let exact = [
            device("a", "Scan 100"),
            device("example:libusb:001:098", "Scan 100"),
        ];
        assert_eq!(
            saved.find_in(&exact).unwrap().name,
            "example:libusb:001:098"
        );
    }

    #[test]
    fn workspace_prefs_round_trip() {
        let path = std::env::temp_dir()
            .join(format!("veriscan-prefs-{}", std::process::id()))
            .join("settings.json");
        let mut prefs = Prefs::default();
        assert_eq!(prefs.theme, ThemeMode::Dark);
        prefs.theme = ThemeMode::Light;
        let input = InputPrefs {
            mode: Some("Color".into()),
            resolution: Some(600.0),
            depth: Some(16),
        };
        let label = "Example Scan 100";
        assert!(prefs.remember_input(label, "Flatbed", input.clone()));
        assert!(!prefs.remember_input(label, "Flatbed", input.clone()));
        prefs.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
        assert_eq!(Prefs::load(&path).input(label, "Flatbed"), Some(&input));
        // Profiles survive a reload with their IDs.
        let raw = ExportSettings {
            format: Format::UnadjustedTiff,
            scope: Scope::All,
            subfolder: Some("exports".into()),
            naming: Naming::Automatic,
            numbering: false,
        };
        let id = prefs.add_profile("Raw Subfolder", raw.clone()).unwrap();
        prefs.save(&path).unwrap();
        let loaded = Prefs::load(&path);
        assert_eq!(loaded.theme, ThemeMode::Light);
        assert_eq!(loaded.profile(&id).unwrap().settings, raw);
        // Existing settings without a `theme` field default to dark.
        fs::write(&path, br#"{"last_device":null}"#).unwrap();
        assert_eq!(Prefs::load(&path).theme, ThemeMode::Dark);
        fs::write(&path, b"not json").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn export_profiles_save_rename_update_delete() {
        let mut prefs = Prefs::default();
        let a = prefs.add_profile("Web", ExportSettings::default()).unwrap();
        assert!(
            prefs
                .add_profile(" web ", ExportSettings::default())
                .is_err(),
            "names are unique"
        );
        assert!(prefs.add_profile("  ", ExportSettings::default()).is_err());
        let bad = ExportSettings {
            subfolder: Some("a/b".into()),
            ..Default::default()
        };
        assert!(prefs.add_profile("Bad", bad.clone()).is_err());
        let b = prefs
            .add_profile("Archive", ExportSettings::default())
            .unwrap();
        assert_ne!(a, b);
        prefs.rename_profile(&a, "Web JPEG").unwrap();
        assert!(prefs.rename_profile(&b, "web jpeg").is_err());
        prefs.rename_profile(&a, "Web JPEG").unwrap();
        let jpeg = ExportSettings {
            format: Format::Jpeg,
            ..Default::default()
        };
        prefs.update_profile(&a, jpeg.clone()).unwrap();
        assert!(prefs.update_profile(&a, bad).is_err());
        assert_eq!(prefs.profile(&a).unwrap().settings, jpeg);
        assert_eq!(prefs.profile(&a).unwrap().name, "Web JPEG");
        assert!(prefs.delete_profile(&a));
        assert!(!prefs.delete_profile(&a));
        assert_eq!(prefs.profiles.len(), 1);
    }
}
