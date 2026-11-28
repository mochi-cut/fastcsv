use std::path::PathBuf;

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use crate::i18n::Language;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

pub const ZOOM_STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub language: Language,
    pub zoom: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { theme: ThemeChoice::default(), language: Language::default(), zoom: 1.0 }
    }
}

impl Global for Settings {}

impl Settings {
    fn path() -> Option<PathBuf> {
        let dir = match std::env::var_os("FASTCSV_CONFIG_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => dirs::config_dir()?.join("fastcsv"),
        };
        Some(dir.join("settings.json"))
    }

    /// One-way read fallback for configs saved under the legacy `fast-csv` directory name.
    fn legacy_path() -> Option<PathBuf> {
        if std::env::var_os("FASTCSV_CONFIG_DIR").is_some() {
            return None;
        }
        Some(dirs::config_dir()?.join("fast-csv").join("settings.json"))
    }

    fn load_from_paths(primary: Option<PathBuf>, legacy: Option<PathBuf>) -> Self {
        let read = |path: PathBuf| {
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str::<Self>(&text).ok()
        };
        let mut settings = primary.and_then(read).or_else(|| legacy.and_then(read)).unwrap_or_default();
        settings.zoom = clamp_zoom(settings.zoom);
        settings
    }

    pub fn load() -> Self {
        Self::load_from_paths(Self::path(), Self::legacy_path())
    }

    fn save(&self) {
        let Some(path) = Self::path() else { return };
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(self).unwrap_or_default()));
        if let Err(e) = result {
            log::warn!("failed to save settings to {}: {e}", path.display());
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn update(cx: &mut App, f: impl FnOnce(&mut Self)) {
        let mut settings = cx.global::<Self>().clone();
        f(&mut settings);
        settings.save();
        cx.set_global(settings);
    }
}

pub fn clamp_zoom(zoom: f32) -> f32 {
    let (min, max) = (ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
    if zoom.is_finite() { zoom.clamp(min, max) } else { 1.0 }
}

pub fn zoom_in(zoom: f32) -> f32 {
    ZOOM_STEPS.iter().copied().find(|&z| z > zoom + 0.001).unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1])
}

pub fn zoom_out(zoom: f32) -> f32 {
    ZOOM_STEPS.iter().rev().copied().find(|&z| z < zoom - 0.001).unwrap_or(ZOOM_STEPS[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_and_defaults() {
        let settings = Settings { theme: ThemeChoice::Dark, language: Language::Ja, zoom: 1.25 };
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(json, r#"{"theme":"dark","language":"ja","zoom":1.25}"#);
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), settings);
        let partial: Settings = serde_json::from_str(r#"{"theme":"light","future":1}"#).unwrap();
        assert_eq!(partial, Settings { theme: ThemeChoice::Light, language: Language::Auto, zoom: 1.0 });
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(zoom_in(1.0), 1.1);
        assert_eq!(zoom_out(1.0), 0.9);
        assert_eq!(zoom_in(1.2), 1.25);
        assert_eq!(zoom_out(1.2), 1.1);
        assert_eq!(zoom_in(3.0), 3.0);
        assert_eq!(zoom_out(0.5), 0.5);
        assert_eq!(clamp_zoom(10.), 3.0);
        assert_eq!(clamp_zoom(f32::NAN), 1.0);
    }

    #[test]
    fn loads_primary_or_falls_back_to_legacy_config() {
        let root = tempfile::tempdir().unwrap();
        let primary = root.path().join("fastcsv").join("settings.json");
        let legacy = root.path().join("fast-csv").join("settings.json");

        assert_eq!(Settings::load_from_paths(Some(primary.clone()), Some(legacy.clone())), Settings::default());

        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, r#"{"theme":"dark","language":"ja","zoom":1.5}"#).unwrap();
        assert_eq!(
            Settings::load_from_paths(Some(primary.clone()), Some(legacy.clone())),
            Settings { theme: ThemeChoice::Dark, language: Language::Ja, zoom: 1.5 }
        );

        std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
        std::fs::write(&primary, r#"{"theme":"light","language":"en","zoom":0.9}"#).unwrap();
        assert_eq!(
            Settings::load_from_paths(Some(primary), Some(legacy)),
            Settings { theme: ThemeChoice::Light, language: Language::En, zoom: 0.9 }
        );
    }
}
