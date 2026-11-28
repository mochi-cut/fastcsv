use std::{ffi::OsString, io::Write as _, path::PathBuf};

pub const APP_NAME: &str = "fastcsv";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
pub enum CliAction {
    Run { paths: Vec<PathBuf>, reuse_window: bool },
    Exit { code: i32, stdout: Option<String>, stderr: Option<String> },
}

/// Parses raw CLI arguments including `argv[0]`.
///
/// Any argument starting with `-` (other than a lone `-`) is an option; open a file whose name starts
/// with `-` by writing its path as `./-name.csv`.
pub fn parse<I>(args: I) -> CliAction
where
    I: IntoIterator<Item = OsString>,
{
    let mut show_help = false;
    let mut show_version = false;
    let mut reuse_window = false;
    let mut paths = Vec::new();

    for arg in args.into_iter().skip(1) {
        if let Some(text) = arg.to_str() {
            match text {
                "--help" => {
                    show_help = true;
                    continue;
                }
                "--version" => {
                    show_version = true;
                    continue;
                }
                "--reuse-window" => {
                    reuse_window = true;
                    continue;
                }
                _ if text.starts_with("--") => return unknown_option(text),
                _ if text.starts_with('-') && text.len() > 1 => {
                    for ch in text[1..].chars() {
                        match ch {
                            'h' => show_help = true,
                            'v' => show_version = true,
                            other => return unknown_option(&format!("-{other}")),
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        paths.push(PathBuf::from(arg));
    }

    if show_help {
        return CliAction::Exit { code: 0, stdout: Some(help_text()), stderr: None };
    }
    if show_version {
        return CliAction::Exit { code: 0, stdout: Some(version_text()), stderr: None };
    }
    CliAction::Run { paths, reuse_window }
}

fn unknown_option(opt: &str) -> CliAction {
    CliAction::Exit {
        code: 2,
        stdout: None,
        stderr: Some(format!("{APP_NAME}: unknown option '{opt}'\nTry '{APP_NAME} --help' for more information.\n")),
    }
}

pub fn help_text() -> String {
    format!(
        "\
{APP_NAME} {APP_VERSION} — Fast native CSV & TSV editor

Usage:
  {APP_NAME} [OPTIONS] [FILE...]

Arguments:
  [FILE...]             CSV or TSV files to open as tabs

Options:
  --reuse-window        Open files as tabs in an existing window if running
  -h, --help            Show this help message and exit
  -v, --version         Print version information and exit
"
    )
}

pub fn version_text() -> String {
    format!("{APP_NAME} {APP_VERSION}\n")
}

pub fn log_startup_binary_size() {
    let Ok(path) = std::env::current_exe() else { return };
    let Ok(meta) = std::fs::metadata(&path) else { return };
    let size = meta.len();
    let mib = size as f64 / (1024.0 * 1024.0);
    log::info!("{APP_NAME} {APP_VERSION} ({mib:.2} MiB, {size} bytes) at {}", path.display());
}

pub fn finish_exit(code: i32, stdout: Option<&str>, stderr: Option<&str>) -> ! {
    #[cfg(windows)]
    windows_console::attach_parent_if_unredirected();

    if let Some(out) = stdout {
        let _ = std::io::stdout().write_all(out.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if let Some(err) = stderr {
        let _ = std::io::stderr().write_all(err.as_bytes());
        let _ = std::io::stderr().flush();
    }
    std::process::exit(code);
}

#[cfg(windows)]
mod windows_console {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const INVALID_HANDLE_VALUE: isize = -1;
    const FILE_TYPE_DISK: u32 = 0x0001;
    const FILE_TYPE_CHAR: u32 = 0x0002;
    const FILE_TYPE_PIPE: u32 = 0x0003;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn GetFileType(h_file: isize) -> u32;
        fn AttachConsole(dw_process_id: u32) -> i32;
    }

    fn has_active_handle(std_handle: u32) -> bool {
        // SAFETY: `GetStdHandle` and `GetFileType` are standard Win32 kernel32 APIs
        // that take integer constants/handles and have no memory safety preconditions.
        unsafe {
            let handle = GetStdHandle(std_handle);
            if handle == 0 || handle == INVALID_HANDLE_VALUE {
                return false;
            }
            matches!(GetFileType(handle), FILE_TYPE_DISK | FILE_TYPE_CHAR | FILE_TYPE_PIPE)
        }
    }

    /// Attach to the parent console only when stdout/stderr are not already attached or redirected
    /// (preserves pipes and `Command::output()`).
    pub(super) fn attach_parent_if_unredirected() {
        if has_active_handle(STD_OUTPUT_HANDLE) || has_active_handle(STD_ERROR_HANDLE) {
            return;
        }
        // SAFETY: Attaching to the parent console is safe when no standard handles are bound.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os_args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_args_runs_empty() {
        assert_eq!(parse(os_args(&["fastcsv"])), CliAction::Run { paths: vec![], reuse_window: false });
    }

    #[test]
    fn positional_paths_preserved() {
        assert_eq!(
            parse(os_args(&["fastcsv", "a.csv", "dir/b.tsv", "-", "./-dash.csv"])),
            CliAction::Run {
                paths: vec![
                    PathBuf::from("a.csv"),
                    PathBuf::from("dir/b.tsv"),
                    PathBuf::from("-"),
                    PathBuf::from("./-dash.csv")
                ],
                reuse_window: false,
            }
        );
    }

    #[test]
    fn reuse_window_flag_sets_option() {
        assert_eq!(
            parse(os_args(&["fastcsv", "--reuse-window"])),
            CliAction::Run { paths: vec![], reuse_window: true }
        );
        assert_eq!(
            parse(os_args(&["fastcsv", "--reuse-window", "a.csv", "b.tsv"])),
            CliAction::Run { paths: vec![PathBuf::from("a.csv"), PathBuf::from("b.tsv")], reuse_window: true }
        );
        assert_eq!(
            parse(os_args(&["fastcsv", "a.csv", "--reuse-window"])),
            CliAction::Run { paths: vec![PathBuf::from("a.csv")], reuse_window: true }
        );
    }

    #[test]
    fn help_flags_exit_zero() {
        for flag in ["-h", "--help"] {
            let CliAction::Exit { code, stdout, stderr } = parse(os_args(&["fastcsv", flag])) else {
                panic!("expected Exit for {flag}");
            };
            assert_eq!(code, 0);
            assert!(stderr.is_none());
            let out = stdout.unwrap();
            assert!(out.contains("Usage:"));
            assert!(out.contains("--reuse-window"));
            assert!(out.contains("-v, --version"));
            assert!(!out.contains("--verbose"));
        }
    }

    #[test]
    fn version_flags_exit_zero() {
        for flag in ["-v", "--version"] {
            let CliAction::Exit { code, stdout, stderr } = parse(os_args(&["fastcsv", flag])) else {
                panic!("expected Exit for {flag}");
            };
            assert_eq!(code, 0);
            assert!(stderr.is_none());
            assert_eq!(stdout.unwrap(), format!("fastcsv {APP_VERSION}\n"));
        }
    }

    #[test]
    fn unknown_flags_exit_two() {
        for args in [
            &["fastcsv", "--definitely-unknown"][..],
            &["fastcsv", "-x"][..],
            &["fastcsv", "-vx"][..],
            &["fastcsv", "-V"][..],
            &["fastcsv", "--verbose"][..],
            &["fastcsv", "--", "a.csv"][..],
        ] {
            let CliAction::Exit { code, stdout, stderr } = parse(os_args(args)) else {
                panic!("expected Exit for {args:?}");
            };
            assert_eq!(code, 2);
            assert!(stdout.is_none());
            let err = stderr.unwrap();
            assert!(err.contains("unknown option"));
            assert!(err.contains("--help"));
        }
    }
}
