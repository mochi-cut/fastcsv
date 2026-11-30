// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

rust_i18n::i18n!("locales", fallback = "en");

// Must precede sibling modules so `tr!` is in scope.
#[macro_use]
mod i18n;

mod actions;
mod cli;
mod disjoint_selection;
mod editor;
mod file_state;
mod find;
mod grid;
mod menu_bar;
mod menus;
mod palette;
mod prompt;
mod recent;
mod row_heights;
mod session;
mod settings;
mod single_instance;
mod store;
mod workspace;

use std::borrow::Cow;

use gpui_kit::{
    assets::{Assets, icon_assets},
    *,
};

use crate::{settings::Settings, workspace::Workspace};

pub const APP_ICON_ASSET: &str = "fastcsv/icon.png";
const APP_ICON_PNG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fastcsv-256.png"));
/// Default log filter when `RUST_LOG` is unset: keep application and framework warnings while
/// silencing harmless `zbus::proxy` XDG portal property-cache warnings on Linux.
const DEFAULT_LOG_FILTER: &str = "warn,zbus::proxy=error";

icon_assets!(ExtraIcons, [WholeWord, Regex, ReplaceAll]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON_ASSET {
            return Ok(Some(Cow::Borrowed(APP_ICON_PNG)));
        }
        if let Some(data) = ExtraIcons.load(path)? {
            return Ok(Some(data));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        if path.is_empty() || APP_ICON_ASSET.starts_with(path) {
            items.push(APP_ICON_ASSET.into());
        }
        Ok(items)
    }
}

#[cfg(target_os = "linux")]
fn load_linux_window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    const ICON_128_PNG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fastcsv-128.png"));
    image::load_from_memory_with_format(ICON_128_PNG, image::ImageFormat::Png)
        .ok()
        .map(|img| std::sync::Arc::new(img.into_rgba8()))
}

fn main() {
    let (paths, reuse_window) = match cli::parse(std::env::args_os()) {
        cli::CliAction::Run { paths, reuse_window } => (paths, reuse_window),
        cli::CliAction::Exit { code, stdout, stderr } => {
            cli::finish_exit(code, stdout.as_deref(), stderr.as_deref());
        }
    };

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(DEFAULT_LOG_FILTER)).init();
    cli::log_startup_binary_size();

    let (open_tx, open_rx) = single_instance::request_channel();
    let instance_guard = match single_instance::startup(reuse_window, &paths, open_tx.clone()) {
        single_instance::Startup::Forwarded => return,
        single_instance::Startup::Primary(guard) => Some(guard),
        single_instance::Startup::Standalone => None,
    };
    let shutdown_handle = instance_guard.as_ref().map(single_instance::InstanceGuard::shutdown_handle);
    // Only the primary instance owns the last session; extra windows neither restore nor overwrite it.
    let owns_session = instance_guard.is_some();

    let app = gpui_kit::application().with_assets(AppAssets);
    let url_tx = open_tx.clone();
    app.on_open_urls(move |urls| {
        let opened = single_instance::urls_to_paths(&urls);
        if !opened.is_empty() {
            let _ = url_tx.send(single_instance::OpenRequest { paths: opened });
        }
    });
    app.on_reopen(move |cx| {
        cx.activate(true);
        let _ = open_tx.send(single_instance::OpenRequest { paths: Vec::new() });
    });
    app.run(move |cx| {
        if let Some(handle) = shutdown_handle {
            cx.on_app_quit(move |_| {
                handle.shutdown();
                std::future::ready(())
            })
            .detach();
        }

        palette::init_platform_font(cx);
        gpui_kit::init(cx);
        palette::install_themes(cx);

        let settings = Settings::load();
        i18n::apply(settings.language);
        log::info!("language: {} (setting: {:?})", &*rust_i18n::locale(), settings.language);
        cx.set_global(settings);
        cx.set_global(recent::RecentFiles::load());
        cx.set_global(file_state::FileStates::load());

        // Register after gpui-component defaults so our bindings win at equal context depth.
        actions::bind_keys(cx);
        prompt::init(cx);
        menus::install(cx);

        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(640.), px(400.))),
            // Windows hides the system caption so the workspace draws a title bar that also holds the menus.
            #[cfg(target_os = "windows")]
            titlebar: Some(TitlebarOptions {
                title: Some(cli::APP_NAME.into()),
                ..gpui_kit::component::TitleBar::title_bar_options()
            }),
            #[cfg(not(target_os = "windows"))]
            titlebar: Some(TitlebarOptions { title: Some(cli::APP_NAME.into()), ..Default::default() }),
            app_id: Some("fastcsv".into()),
            #[cfg(target_os = "linux")]
            icon: load_linux_window_icon(),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            palette::apply_theme(Settings::get(cx).theme, window, cx);
            let session = owns_session.then(session::Session::load);
            cx.new(|cx| Workspace::new(paths, session, Some(open_rx), window, cx))
        })
        .expect("failed to open window");
        cx.activate(true);
    });
    drop(instance_guard);
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AssetSource, assets::IconName};
    use log::{Level, Log as _, Metadata};

    use super::{APP_ICON_ASSET, AppAssets, DEFAULT_LOG_FILTER};

    #[test]
    fn default_log_filter_silences_zbus_proxy_warn_only() {
        let logger = env_logger::Builder::new().parse_filters(DEFAULT_LOG_FILTER).build();
        let enabled = |target, level| logger.enabled(&Metadata::builder().target(target).level(level).build());

        assert!(enabled("fastcsv", Level::Warn));
        assert!(enabled("fastcsv::palette", Level::Warn));
        assert!(!enabled("fastcsv", Level::Info));
        assert!(enabled("gpui::text_system", Level::Warn));
        assert!(!enabled("zbus::proxy", Level::Warn));
        assert!(enabled("zbus::proxy", Level::Error));

        // Explicit `RUST_LOG` values override the default filter completely.
        let override_logger = env_logger::Builder::new().parse_filters("warn,zbus::proxy=warn").build();
        assert!(override_logger.enabled(&Metadata::builder().target("zbus::proxy").level(Level::Warn).build()));
    }

    #[test]
    fn app_icon_loads() {
        let loaded = AppAssets.load(APP_ICON_ASSET).expect("asset load should succeed");
        let bytes = loaded.unwrap_or_else(|| panic!("missing icon asset: {APP_ICON_ASSET}"));
        assert!(!bytes.is_empty(), "empty icon asset: {APP_ICON_ASSET}");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "expected PNG payload");
    }

    #[test]
    fn find_ui_icons_load() {
        let icons = [
            IconName::ChevronRight,
            IconName::ChevronDown,
            IconName::ChevronUp,
            IconName::CaseSensitive,
            IconName::WholeWord,
            IconName::Regex,
            IconName::ArrowUp,
            IconName::ArrowDown,
            IconName::Close,
            IconName::Replace,
            IconName::ReplaceAll,
            IconName::WindowMinimize,
            IconName::WindowMaximize,
            IconName::WindowRestore,
            IconName::WindowClose,
        ];
        for icon in icons {
            let path = icon.path();
            let loaded = AppAssets.load(path.as_ref()).expect("asset load should succeed");
            let bytes = loaded.unwrap_or_else(|| panic!("missing icon asset: {path}"));
            assert!(!bytes.is_empty(), "empty icon asset: {path}");
        }
    }
}
