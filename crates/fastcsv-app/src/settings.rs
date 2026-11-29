use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use crate::{i18n::Language, store};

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

    /// Missing or unreadable files yield the defaults.
    fn load_from(path: &Path) -> Self {
        let mut settings: Self = store::load_json(path);
        settings.zoom = clamp_zoom(settings.zoom);
        settings
    }

    pub fn load() -> Self {
        Self::path().map(|path| Self::load_from(&path)).unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Err(e) = store::save_json(&path, self) {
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
    fn loads_saved_settings_or_defaults() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        assert_eq!(Settings::load_from(&path), Settings::default(), "missing file loads defaults");

        std::fs::write(&path, r#"{"theme":"light","language":"en","zoom":9}"#).unwrap();
        assert_eq!(
            Settings::load_from(&path),
            Settings { theme: ThemeChoice::Light, language: Language::En, zoom: 3.0 },
            "zoom is clamped on load"
        );

        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default(), "corrupt file loads defaults");
    }
}
