use std::path::{Path, PathBuf};

fn main() {
    // Rebuild when locale files change (`rust-i18n`'s `i18n!` macro loads them at compile time).
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/icons");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-env-changed=FASTCSV_ICONS_DIR");

    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("missing OUT_DIR"));
    let icons_dir = resolve_icons_dir(&manifest_dir);

    for name in ["fastcsv-256.png", "fastcsv-128.png"] {
        copy_icon(&icons_dir, &out_dir, name);
    }

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources(&icons_dir, &out_dir);
    }
}

fn resolve_icons_dir(manifest_dir: &Path) -> PathBuf {
    let default_dir = manifest_dir.join("../../assets/icons");
    if default_dir.join("fastcsv-256.png").is_file() {
        return default_dir;
    }
    if let Some(dir) = std::env::var_os("FASTCSV_ICONS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    panic!(
        "missing pre-rendered icons in {} (run `cargo run --manifest-path tools/gen-icons/Cargo.toml` or set FASTCSV_ICONS_DIR)",
        default_dir.display()
    );
}

fn copy_icon(icons_dir: &Path, out_dir: &Path, name: &str) {
    let src = icons_dir.join(name);
    println!("cargo:rerun-if-changed={}", src.display());
    let dst = out_dir.join(name);
    std::fs::copy(&src, &dst).unwrap_or_else(|e| panic!("failed to copy {} to {}: {e}", src.display(), dst.display()));
}

#[cfg(windows)]
fn embed_windows_resources(icons_dir: &Path, out_dir: &Path) {
    copy_icon(icons_dir, out_dir, "fastcsv.ico");

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (major, minor, patch) = parse_semver(&version);

    // Note: Do NOT embed RT_MANIFEST here — gpui-pre already embeds `1 RT_MANIFEST`.
    // Keep Resource ID `1` for ICON so gpui-pre-windows `LoadImageW(PCWSTR(1))` loads the window/taskbar icon.
    let rc_content = format!(
        r#"1 ICON "fastcsv.ico"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "Fast CSV - Fast native CSV & TSV editor"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "fastcsv"
            VALUE "OriginalFilename", "fastcsv.exe"
            VALUE "ProductName", "Fast CSV"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    let rc_path = out_dir.join("fastcsv.rc");
    std::fs::write(&rc_path, rc_content).expect("failed to write fastcsv.rc");

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile Windows icon and version resources");
}

#[cfg(windows)]
fn parse_semver(version: &str) -> (u16, u16, u16) {
    let core = version.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut parts = core.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}
