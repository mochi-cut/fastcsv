use std::rc::Rc;

use gpui_kit::{
    App, Font, Hsla, SharedString, Window, black,
    component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry},
};
use serde_json::Value;

use crate::settings::ThemeChoice;

const DARK_OVERRIDES: &str = include_str!("../themes/dark.json");
const LIGHT_OVERRIDES: &str = include_str!("../themes/light.json");
#[cfg(target_os = "linux")]
const SYSTEM_UI_FONT: &str = ".SystemUIFont";
/// Preferred Linux UI sans-serif families, aligned with GPUI's fallback stack and common distros.
#[cfg(any(target_os = "linux", test))]
const LINUX_UI_FONTS: &[&str] = &[
    "Ubuntu",          // Ubuntu
    "Ubuntu Sans",     // Ubuntu 24.04+
    "Adwaita Sans",    // GNOME 47+
    "Cantarell",       // GNOME / Fedora
    "Noto Sans",       // KDE / Arch
    "DejaVu Sans",     // Universal fallback
    "Liberation Sans", // Common fallback
];

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub background: Hsla,
    pub foreground: Hsla,
    pub muted_foreground: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub hover_foreground: Hsla,
    pub grid_line: Hsla,
    pub header_background: Hsla,
    pub header_foreground: Hsla,
    pub header_highlight: Hsla,
    pub header_selected: Hsla,
    pub header_selected_foreground: Hsla,
    pub selection: Hsla,
    pub selection_border: Hsla,
    pub active_cell: Hsla,
    pub unsaved_cell: Hsla,
    pub search_match: Hsla,
    pub search_current: Hsla,
    pub drag_ghost: Hsla,
    pub scrollbar_thumb: Hsla,
    pub scrollbar_thumb_hover: Hsla,
    pub menu_bar: Hsla,
    pub menu_bar_border: Hsla,
    pub tab_bar: Hsla,
    pub tab: Hsla,
    pub tab_foreground: Hsla,
    pub tab_active_foreground: Hsla,
    pub status_bar: Hsla,
    pub status_bar_border: Hsla,
    pub warning_bar: Hsla,
    pub error_foreground: Hsla,
    pub overlay: Hsla,
    pub dialog: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::from_theme(cx.theme())
    }

    pub fn from_theme(t: &Theme) -> Self {
        let dark = t.is_dark();
        let pick = |light: f32, dark_value: f32| if dark { dark_value } else { light };
        // Both themes carry the green accent in their table colors (see `themes/*.json`).
        let cell_accent = t.table_active_border;
        Self {
            background: t.background,
            foreground: t.foreground,
            muted_foreground: t.muted_foreground,
            border: t.border,
            // Same as gpui-component's ghost `Button` hover, so hand-drawn hover targets (tab close,
            // name box, zoom) match the toolbar and find-bar buttons.
            hover: if dark { t.accent.opacity(0.5) } else { t.accent },
            hover_foreground: t.accent_foreground,

            grid_line: t.table_row_border,
            header_background: t.table_head,
            header_foreground: t.table_head_foreground,
            header_highlight: cell_accent.opacity(pick(0.15, 0.22)),
            header_selected: cell_accent,
            header_selected_foreground: t.background,
            selection: t.table_active,
            selection_border: cell_accent.opacity(pick(0.60, 0.80)),
            active_cell: cell_accent,
            // Blue keeps unsaved edits a distinct hue from the green selection.
            unsaved_cell: t.blue.opacity(pick(0.14, 0.18)),
            search_match: t.yellow.opacity(pick(0.30, 0.22)),
            search_current: t.yellow.opacity(pick(0.55, 0.42)),
            drag_ghost: cell_accent.opacity(pick(0.12, 0.18)),
            scrollbar_thumb: t.scrollbar_thumb,
            // The light theme's hover thumb only differs in alpha, so darken it to make hover visible.
            scrollbar_thumb_hover: if dark {
                t.scrollbar_thumb_hover
            } else {
                Hsla { l: (t.scrollbar_thumb_hover.l - 0.15).max(0.), ..t.scrollbar_thumb_hover }
            },

            menu_bar: t.title_bar,
            menu_bar_border: t.title_bar_border,
            tab_bar: t.tab_bar,
            tab: t.tab,
            tab_foreground: t.tab_foreground,
            tab_active_foreground: t.tab_active_foreground,
            status_bar: t.status_bar,
            status_bar_border: t.status_bar_border,
            warning_bar: t.warning.opacity(pick(0.18, 0.22)),
            error_foreground: t.danger,

            overlay: black().opacity(pick(0.25, 0.5)),
            dialog: t.popover,
        }
    }
}

/// Pre-seeds the global `Theme` with an installed UI font before `gpui_kit::init` runs.
///
/// On Linux, `gpui_component::theme::init` otherwise probes `.SystemUIFont` on startup, causing
/// `gpui::text_system` to log a `WARN` when the family GPUI maps it to is not installed.
pub fn init_platform_font(cx: &mut App) {
    if cx.has_global::<Theme>() {
        return;
    }
    if let Some(family) = resolve_platform_font(cx) {
        let mut theme = Theme::default();
        theme.font_family = family;
        cx.set_global(theme);
    }
}

/// Returns the current text font with the active theme's font family applied.
///
/// Outside `prepaint`/`paint` (such as action handlers or `render`), `window.text_style()` falls
/// back to GPUI's default `.SystemUIFont` instead of the `Root` theme font.
pub fn text_font(window: &Window, cx: &App) -> Font {
    let mut font = window.text_style().font();
    if cx.has_global::<Theme>() {
        font.family = cx.theme().font_family.clone();
    }
    font
}

/// Overlays `themes/dark.json` and `themes/light.json` onto the default themes; takes effect on the
/// next [`apply_theme`].
pub fn install_themes(cx: &mut App) {
    if !cx.has_global::<Theme>() {
        return;
    }
    let platform_font = resolve_platform_font(cx);
    let registry = ThemeRegistry::global(cx);
    let (base_dark, base_light) = (registry.default_dark_theme().clone(), registry.default_light_theme().clone());
    match overlay(&base_dark, DARK_OVERRIDES) {
        Ok(dark) => Theme::global_mut(cx).dark_theme = Rc::new(with_font_fallback(dark, platform_font.as_ref())),
        Err(e) => log::warn!("failed to apply the dark theme colors: {e:#}"),
    }
    match overlay(&base_light, LIGHT_OVERRIDES) {
        Ok(light) => Theme::global_mut(cx).light_theme = Rc::new(with_font_fallback(light, platform_font.as_ref())),
        Err(e) => log::warn!("failed to apply the light theme colors: {e:#}"),
    }
}

#[cfg(target_os = "linux")]
fn resolve_platform_font(cx: &App) -> Option<SharedString> {
    if cx.has_global::<Theme>() {
        let current = &Theme::global(cx).font_family;
        if current.as_ref() != SYSTEM_UI_FONT {
            return Some(current.clone());
        }
    }
    pick_linux_font(&cx.text_system().all_font_names())
}

#[cfg(not(target_os = "linux"))]
fn resolve_platform_font(_cx: &App) -> Option<SharedString> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn pick_linux_font(installed: &[String]) -> Option<SharedString> {
    LINUX_UI_FONTS
        .iter()
        .copied()
        .find(|&candidate| installed.iter().any(|name| name.as_str() == candidate))
        .map(SharedString::from)
}

fn with_font_fallback(mut theme: ThemeConfig, fallback: Option<&SharedString>) -> ThemeConfig {
    if theme.font_family.is_none() {
        theme.font_family = fallback.cloned();
    }
    theme
}

fn overlay(base: &ThemeConfig, overrides: &str) -> anyhow::Result<ThemeConfig> {
    let overrides: Value = serde_json::from_str(overrides)?;
    let mut theme = base.clone();
    if let Some(name) = overrides.get("name").and_then(Value::as_str) {
        theme.name = name.to_string().into();
    }
    if let Some(colors) = overrides.get("colors") {
        let mut merged = serde_json::to_value(&theme.colors)?;
        if let (Value::Object(merged), Value::Object(colors)) = (&mut merged, colors) {
            merged.extend(colors.clone());
        }
        theme.colors = serde_json::from_value(merged)?;
    }
    Ok(theme)
}

pub fn apply_theme(choice: ThemeChoice, window: &mut Window, cx: &mut App) {
    match choice {
        ThemeChoice::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    window.refresh();
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::ThemeColor;

    use super::*;

    #[test]
    fn overrides_use_known_keys() {
        for (overrides, name) in [(DARK_OVERRIDES, "fastcsv Dark"), (LIGHT_OVERRIDES, "fastcsv Light")] {
            let theme = overlay(&ThemeConfig::default(), overrides).unwrap();
            assert_eq!(theme.name.as_ref(), name);
            // Serde silently ignores unknown keys on deserialize; round-trip to catch typos.
            let overrides: Value = serde_json::from_str(overrides).unwrap();
            let colors = serde_json::to_value(&theme.colors).unwrap();
            for (key, value) in overrides["colors"].as_object().unwrap() {
                assert_eq!(&colors[key], value, "unknown theme color key in {name}: {key}");
            }
        }
    }

    /// The default theme of `mode` with the matching fastcsv overrides applied, as `install_themes` does.
    fn overlaid_theme(mode: ThemeMode) -> Theme {
        let (colors, overrides) = match mode {
            ThemeMode::Dark => (ThemeColor::dark(), DARK_OVERRIDES),
            ThemeMode::Light => (ThemeColor::light(), LIGHT_OVERRIDES),
        };
        let mut base = ThemeConfig::default();
        base.mode = mode;
        let config = Rc::new(overlay(&base, overrides).unwrap());
        let mut theme = Theme::from(colors.as_ref());
        theme.apply_config(&config);
        assert_eq!(theme.is_dark(), mode == ThemeMode::Dark);
        theme
    }

    #[test]
    fn dark_and_light_palettes_separate_selection_and_unsaved() {
        let hue_distance = |a: f32, b: f32| {
            let d = (a - b).abs();
            d.min(1.0 - d)
        };
        for (mode, label) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
            let theme = overlaid_theme(mode);
            let palette = Palette::from_theme(&theme);

            assert_eq!(palette.active_cell, theme.table_active_border);
            assert_eq!(palette.selection, theme.table_active);
            assert!(
                (0.35..0.50).contains(&palette.active_cell.h),
                "expected mint/emerald hue for {label} active_cell, got {}",
                palette.active_cell.h
            );
            assert!(
                hue_distance(palette.unsaved_cell.h, palette.active_cell.h) > 0.10,
                "{label} unsaved_cell hue ({}) too close to active_cell hue ({})",
                palette.unsaved_cell.h,
                palette.active_cell.h
            );
            assert!(
                hue_distance(palette.unsaved_cell.h, palette.search_match.h) > 0.10,
                "{label} unsaved_cell hue ({}) too close to search_match hue ({})",
                palette.unsaved_cell.h,
                palette.search_match.h
            );
        }
    }

    #[test]
    fn hover_is_visible_on_every_chrome_surface() {
        for (mode, label) in [(ThemeMode::Dark, "dark"), (ThemeMode::Light, "light")] {
            let palette = Palette::from_theme(&overlaid_theme(mode));
            let surfaces = [
                ("background", palette.background),
                ("menu_bar", palette.menu_bar),
                ("tab_bar", palette.tab_bar),
                ("status_bar", palette.status_bar),
                ("dialog", palette.dialog),
            ];
            for (name, surface) in surfaces {
                let (a, b) = (surface.to_rgb(), surface.blend(palette.hover).to_rgb());
                let diff = (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs()) * 255.;
                assert!(diff >= 10., "{label} hover barely shows on {name}: {diff:.1}/255");
            }
        }
    }

    #[test]
    fn overlay_keeps_other_colors() {
        let mut base = ThemeConfig::default();
        base.colors.ring = Some("#123456".into());
        let theme = overlay(&base, r##"{ "colors": { "background": "#000000" } }"##).unwrap();
        assert_eq!(theme.colors.background.as_deref(), Some("#000000"));
        assert_eq!(theme.colors.ring.as_deref(), Some("#123456"));
    }

    #[test]
    fn pick_linux_font_prefers_platform_ui_order() {
        let names = |items: &[&str]| items.iter().copied().map(str::to_owned).collect::<Vec<_>>();

        assert_eq!(pick_linux_font(&names(&["DejaVu Sans", "Ubuntu"])).as_deref(), Some("Ubuntu"));
        assert_eq!(pick_linux_font(&names(&["Noto Sans", "Cantarell"])).as_deref(), Some("Cantarell"));
        assert_eq!(pick_linux_font(&names(&["Liberation Sans", "DejaVu Sans"])).as_deref(), Some("DejaVu Sans"));
        assert_eq!(pick_linux_font(&names(&["Liberation Sans"])).as_deref(), Some("Liberation Sans"));
        assert_eq!(pick_linux_font(&names(&["Some Unknown Font"])), None);
        assert_eq!(pick_linux_font(&[]), None);
    }

    #[test]
    fn with_font_fallback_sets_missing_font_and_keeps_explicit() {
        let fallback = SharedString::from("Ubuntu");

        let filled = with_font_fallback(ThemeConfig::default(), Some(&fallback));
        assert_eq!(filled.font_family.as_deref(), Some("Ubuntu"));

        let mut explicit = ThemeConfig::default();
        explicit.font_family = Some(SharedString::from("Inter"));
        let kept = with_font_fallback(explicit, Some(&fallback));
        assert_eq!(kept.font_family.as_deref(), Some("Inter"));

        let untouched = with_font_fallback(ThemeConfig::default(), None);
        assert_eq!(untouched.font_family, None);
    }
}
