//! Headless CLI behavior and executable binary-size checks for `fastcsv`.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_fastcsv");

#[test]
fn cli_version_prints_name_and_version() {
    let out = Command::new(BIN).arg("--version").output().expect("failed to run fastcsv --version");
    assert!(out.status.success(), "expected exit 0, got {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected = format!("fastcsv {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(stdout.trim(), expected);
    assert!(out.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn cli_short_version_prints_name_and_version() {
    let out = Command::new(BIN).arg("-v").output().expect("failed to run fastcsv -v");
    assert!(out.status.success(), "expected exit 0, got {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), format!("fastcsv {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn cli_removed_flags_are_unknown() {
    for flag in ["-V", "--verbose", "--"] {
        let out = Command::new(BIN).arg(flag).output().unwrap_or_else(|e| panic!("failed to run fastcsv {flag}: {e}"));
        assert_eq!(out.status.code(), Some(2), "expected exit code 2 for {flag}, got {:?}", out.status);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("unknown option"), "stderr for {flag} should report an unknown option:\n{stderr}");
    }
}

#[test]
fn cli_help_exits_zero_with_usage() {
    let out = Command::new(BIN).arg("--help").output().expect("failed to run fastcsv --help");
    assert!(out.status.success(), "expected exit 0, got {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Usage:"), "missing Usage in:\n{stdout}");
    assert!(stdout.contains("fastcsv"), "missing binary name in:\n{stdout}");
    assert!(stdout.contains("--reuse-window"), "missing --reuse-window in:\n{stdout}");
    assert!(stdout.contains("--version"), "missing --version in:\n{stdout}");
    assert!(out.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn cli_unknown_flag_exits_two() {
    let out =
        Command::new(BIN).arg("--definitely-unknown").output().expect("failed to run fastcsv --definitely-unknown");
    assert_eq!(out.status.code(), Some(2), "expected exit code 2, got {:?}", out.status);
    assert!(out.stdout.is_empty(), "unexpected stdout: {}", String::from_utf8_lossy(&out.stdout));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--definitely-unknown"), "stderr should name bad flag:\n{stderr}");
}

#[test]
// Debug binaries say nothing about the shipped size: Linux embeds the debug info (over 1 GiB), while Windows
// moves it to a separate PDB. CI's release-check job runs this test with `--release`.
#[cfg_attr(debug_assertions, ignore = "binary size is only budgeted for release builds")]
fn binary_size_within_budget() {
    let size = std::fs::metadata(BIN).expect("failed to stat fastcsv executable").len();
    let mib = size as f64 / (1024.0 * 1024.0);
    let default_max: u64 = if cfg!(target_os = "windows") { 40 * 1024 * 1024 } else { 50 * 1024 * 1024 };
    let max_bytes =
        std::env::var("FASTCSV_MAX_BIN_BYTES").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(default_max);

    eprintln!(
        "fastcsv binary size: {mib:.2} MiB ({size} bytes; budget: {:.2} MiB / {max_bytes} bytes)",
        max_bytes as f64 / (1024.0 * 1024.0)
    );
    assert!(size > 0, "binary must be non-empty");
    assert!(size <= max_bytes, "fastcsv binary ({size} bytes / {mib:.2} MiB) exceeded budget ({max_bytes} bytes)");
}
