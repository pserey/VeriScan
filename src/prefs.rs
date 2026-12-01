//! App preferences stored as JSON in the user's configuration directory.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub last_device: Option<DeviceRef>,
    /// Device key → source → Input selection.
    pub inputs: BTreeMap<String, BTreeMap<String, InputPrefs>>,
    pub base_folder: Option<PathBuf>,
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

    fn device(name: &str, model: &str) -> DeviceSummary {
        DeviceSummary {
            name: name.into(),
            vendor: "HP".into(),
            model: model.into(),
            kind: "flatbed scanner".into(),
        }
    }

    #[test]
    fn workspace_last_device_matches_unambiguously() {
        let saved = DeviceRef::of(&device("genesys:libusb:001:098", "G4050"));
        let replugged = [
            device("genesys:libusb:001:101", "G4050"),
            device("test:0", "x"),
        ];
        assert_eq!(
            saved.find_in(&replugged).unwrap().name,
            "genesys:libusb:001:101"
        );
        let two = [device("a", "G4050"), device("b", "G4050")];
        assert!(saved.find_in(&two).is_none(), "ambiguous");
        let exact = [
            device("a", "G4050"),
            device("genesys:libusb:001:098", "G4050"),
        ];
        assert_eq!(
            saved.find_in(&exact).unwrap().name,
            "genesys:libusb:001:098"
        );
    }

    #[test]
    fn workspace_prefs_round_trip() {
        let path = std::env::temp_dir()
            .join(format!("veriscan-prefs-{}", std::process::id()))
            .join("settings.json");
        let mut prefs = Prefs::default();
        let input = InputPrefs {
            mode: Some("Color".into()),
            resolution: Some(600.0),
            depth: Some(16),
        };
        assert!(prefs.remember_input("HP G4050", "Flatbed", input.clone()));
        assert!(!prefs.remember_input("HP G4050", "Flatbed", input.clone()));
        prefs.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
        assert_eq!(
            Prefs::load(&path).input("HP G4050", "Flatbed"),
            Some(&input)
        );
        fs::write(&path, b"not json").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
