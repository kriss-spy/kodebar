//! Upstream CLI discovery and bounded non-interactive token refresh helpers.
//!
//! Normal Probes stay direct HTTP reads against each CLI's existing Credential
//! File. When an access token expires or is rejected with 401, Kodebar invokes
//! the installed CLI once so that CLI can refresh its own credentials using its
//! native OAuth client and lock protocol. If a provider's CLI is not installed,
//! Kodebar skips probing that provider.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::ProbeError;

pub const CLI_REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

pub fn find_grok() -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(grok_home) = env_abs_path("GROK_HOME") {
        extra.push(grok_home.join("bin"));
    }
    if let Some(home) = env_abs_path("HOME") {
        extra.push(home.join(".grok/bin"));
        extra.push(home.join(".local/bin"));
    }
    find_binary_in("grok", std::env::var_os("PATH").as_deref(), &extra, None)
}

pub fn find_agy() -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(home) = env_abs_path("HOME") {
        extra.push(home.join(".local/bin"));
    }
    find_binary_in("agy", std::env::var_os("PATH").as_deref(), &extra, None)
}

pub fn find_opencode() -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(home) = env_abs_path("HOME") {
        extra.push(home.join(".opencode/bin"));
        extra.push(home.join(".local/bin"));
    }
    find_binary_in(
        "opencode",
        std::env::var_os("PATH").as_deref(),
        &extra,
        None,
    )
}

pub fn find_codex() -> Option<PathBuf> {
    let mut extra = Vec::new();
    let mut nvm_root = None;
    if let Some(home) = env_abs_path("HOME") {
        extra.push(home.join(".local/bin"));
        extra.push(home.join(".npm-global/bin"));
        extra.push(home.join(".local/share/pnpm"));
        extra.push(home.join(".bun/bin"));
        extra.push(home.join(".volta/bin"));
        extra.push(home.join(".fnm/current/bin"));
        nvm_root = Some(home.join(".nvm/versions/node"));
    }
    find_binary_in(
        "codex",
        std::env::var_os("PATH").as_deref(),
        &extra,
        nvm_root.as_deref(),
    )
}

fn env_abs_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn parse_semver_key(name: &str) -> (u64, u64, u64) {
    let trimmed = name.strip_prefix('v').unwrap_or(name);
    let mut parts = trimmed
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_binary_in(
    name: &str,
    path_env: Option<&OsStr>,
    extra_dirs: &[PathBuf],
    nvm_versions_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path_env) = path_env {
        for dir in std::env::split_paths(path_env) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    for dir in extra_dirs {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(versions_dir) = nvm_versions_dir
        && let Ok(entries) = std::fs::read_dir(versions_dir)
    {
        let mut versions: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let file_name = entry.file_name().into_string().ok()?;
                Some((parse_semver_key(&file_name), entry.path()))
            })
            .collect();
        versions.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, version_dir) in versions {
            let candidate = version_dir.join("bin").join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Run an upstream CLI refresh command non-interactively with a strict timeout.
///
/// Prepends the binary's directory to `PATH` so shebang wrappers (such as
/// nvm-installed Node scripts) resolve their sibling runtime even under a
/// minimal systemd user environment.
pub fn run_refresh(
    binary: &Path,
    args: &[&str],
    remove_env: &[&str],
    timeout: Duration,
) -> Result<(), ProbeError> {
    let mut command = Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in remove_env {
        command.env_remove(key);
    }
    if let Some(parent) = binary.parent() {
        let mut paths = vec![parent.to_path_buf()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            command.env("PATH", joined);
        }
    }
    let mut child = command.spawn().map_err(|_| {
        ProbeError::Io(format!(
            "failed to launch {} for token refresh",
            binary.display()
        ))
    })?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => return Ok(()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ProbeError::Io(format!(
                        "{} token refresh timed out",
                        binary.file_name().and_then(OsStr::to_str).unwrap_or("CLI")
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProbeError::Io(
                    "failed while waiting for CLI refresh".into(),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn make_executable(path: &Path, script: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn finds_binary_across_path_extra_dirs_and_newest_nvm_version() {
        let dir = tempfile::tempdir().unwrap();
        let nvm_root = dir.path().join(".nvm/versions/node");
        let old_bin = nvm_root.join("v20.11.0/bin/codex");
        let new_bin = nvm_root.join("v22.23.4/bin/codex");
        make_executable(&old_bin, "#!/bin/sh\nexit 0\n");
        make_executable(&new_bin, "#!/bin/sh\nexit 0\n");
        assert_eq!(
            find_binary_in("codex", Some(OsStr::new("")), &[], Some(&nvm_root)),
            Some(new_bin.clone())
        );

        let extra_dir = dir.path().join("extra");
        let extra_bin = extra_dir.join("codex");
        make_executable(&extra_bin, "#!/bin/sh\nexit 0\n");
        assert_eq!(
            find_binary_in(
                "codex",
                Some(OsStr::new("")),
                std::slice::from_ref(&extra_dir),
                Some(&nvm_root)
            ),
            Some(extra_bin.clone())
        );

        let path_dir = dir.path().join("path");
        let path_bin = path_dir.join("codex");
        make_executable(&path_bin, "#!/bin/sh\nexit 0\n");
        assert_eq!(
            find_binary_in(
                "codex",
                Some(path_dir.as_os_str()),
                &[extra_dir],
                Some(&nvm_root)
            ),
            Some(path_bin)
        );
    }

    #[test]
    fn ignores_non_executable_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("grok");
        std::fs::write(&file, "not executable").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            find_binary_in("grok", Some(dir.path().as_os_str()), &[], None),
            None
        );
    }

    #[test]
    fn run_refresh_prepends_binary_dir_and_enforces_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("sibling-helper");
        make_executable(&helper, "#!/bin/sh\nexit 0\n");
        let runner = dir.path().join("runner");
        make_executable(&runner, "#!/bin/sh\nsibling-helper\n");
        run_refresh(&runner, &[], &[], Duration::from_secs(2)).unwrap();

        let sleeper = dir.path().join("sleeper");
        make_executable(&sleeper, "#!/bin/sh\nsleep 5\n");
        let error = run_refresh(&sleeper, &[], &[], Duration::from_millis(150)).unwrap_err();
        assert!(matches!(error, ProbeError::Io(msg) if msg.contains("timed out")));
    }
}
