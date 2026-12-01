//! Finding the user's `claude` executable and checking it's new enough. The TS backend never
//! needed this: the Agent SDK bundled its own Claude Code (the 246 MB binary #90 drops). Users
//! need Claude Code installed anyway to `/login`, so the app uses that copy instead.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The oldest Claude Code this provider speaks to. Chosen from the CLI's changelog for what the
/// stream-json control protocol we use needs:
/// - 2.1.210: SDK MCP servers registered by the `initialize` control request connect straight
///   away, so our tools are there for the first turn (before, only from the next one);
/// - 2.1.251: a lost SDK MCP handshake times out instead of hanging the chat forever;
/// - 2.1.281: resumed stream-json sessions no longer fail every turn when an earlier assistant
///   message had plain-string content.
///
/// The Agent SDK the TS backend used (0.3.296) bundled 2.1.296, so this is a little older than
/// what the TS version ran.
/// Stops Windows opening a console window for `claude`. The desktop app is a GUI process, so
/// any console program it starts gets a fresh console unless told not to — one per chat turn.
pub(super) fn hide_console(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub const MIN_VERSION: Version = Version(2, 1, 281);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Reads the version from `claude --version`'s output, e.g. `2.1.310 (Claude Code)`.
pub fn parse_version(output: &str) -> Option<Version> {
    let first = output.split_whitespace().next()?;
    // A pre-release suffix (`2.1.0-beta.1`) doesn't change which release it is for our check.
    let core = first.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    let version = Version(parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() {
        return None;
    }
    Some(version)
}

/// The executable names to look for on PATH. On Windows the native installer gives
/// `claude.exe`, and an npm global install a `claude.cmd` shim.
fn executable_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["claude.exe", "claude.cmd", "claude"]
    } else {
        &["claude"]
    }
}

/// The usual install folders, for when the app is started without the user's shell PATH (a
/// desktop launcher, say). From the CLI's own installer and `claude doctor`:
/// - the native installer's `~/.local/bin/claude` (`%USERPROFILE%\.local\bin\claude.exe` on
///   Windows);
/// - the older "local" install, `~/.claude/local/claude`;
/// - npm global installs: `~/.npm-global/bin` (the prefix Claude Code's docs suggest),
///   `%APPDATA%\npm` on Windows, and the default prefixes `/usr/local/bin` and Homebrew's
///   `/opt/homebrew/bin` (which also has the Homebrew cask).
fn install_locations(home: Option<&Path>, appdata: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        if let Some(home) = home {
            out.push(home.join(".local").join("bin").join("claude.exe"));
            out.push(home.join(".claude").join("local").join("claude.exe"));
            out.push(home.join(".claude").join("local").join("claude.cmd"));
        }
        if let Some(appdata) = appdata {
            out.push(appdata.join("npm").join("claude.cmd"));
        }
    } else {
        if let Some(home) = home {
            out.push(home.join(".local/bin/claude"));
            out.push(home.join(".claude/local/claude"));
            out.push(home.join(".npm-global/bin/claude"));
        }
        out.push(PathBuf::from("/usr/local/bin/claude"));
        out.push(PathBuf::from("/opt/homebrew/bin/claude"));
    }
    out
}

/// Where `claude` was looked for, and where (if anywhere) it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    Found(PathBuf),
    /// `CLAUDE_CODE_PATH` is set but nothing is there. Not falling back to PATH here: a setting
    /// the user made on purpose should say it's wrong rather than quietly use another copy.
    ConfiguredMissing(PathBuf),
    NotFound,
}

/// `CLAUDE_CODE_PATH`, then PATH, then the usual install folders.
pub fn locate(configured: Option<&str>) -> Located {
    let home = std::env::home_dir();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    locate_in(
        configured,
        std::env::var_os("PATH").as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

pub(crate) fn locate_in(
    configured: Option<&str>,
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    appdata: Option<&Path>,
) -> Located {
    if let Some(configured) = configured {
        let path = expand_tilde(configured, home);
        return if path.is_file() {
            Located::Found(path)
        } else {
            Located::ConfiguredMissing(path)
        };
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            for name in executable_names() {
                let candidate = dir.join(name);
                if is_executable(&candidate) {
                    return Located::Found(candidate);
                }
            }
        }
    }
    install_locations(home, appdata)
        .into_iter()
        .find(|p| is_executable(p))
        .map(Located::Found)
        .unwrap_or(Located::NotFound)
}

fn expand_tilde(value: &str, home: Option<&Path>) -> PathBuf {
    match (value.strip_prefix("~/").or(value.strip_prefix("~\\")), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if value == "~" => home.map(Path::to_path_buf).unwrap_or_else(|| value.into()),
        _ => PathBuf::from(value),
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Runs `claude --version`. Bounded so a wedged CLI can't hang the providers list.
pub async fn read_version(
    exe: &Path,
    env: &[(String, String)],
    cwd: Option<&Path>,
) -> Result<Version, String> {
    let mut cmd = tokio::process::Command::new(exe);
    hide_console(&mut cmd)
        .arg("--version")
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "it didn't answer within 15 seconds".to_string())?
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("it exited with {}", output.status)
        } else {
            detail.to_string()
        });
    }
    parse_version(&stdout).ok_or_else(|| format!("unexpected output {:?}", stdout.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_version_output() {
        assert_eq!(
            parse_version("2.1.310 (Claude Code)\n"),
            Some(Version(2, 1, 310))
        );
        assert_eq!(parse_version("2.1.0-beta.3"), Some(Version(2, 1, 0)));
        assert_eq!(parse_version("Claude Code"), None);
        assert_eq!(parse_version("2.1"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn versions_order_numerically() {
        assert!(Version(2, 1, 310) >= MIN_VERSION);
        assert!(Version(2, 1, 99) < MIN_VERSION);
        assert!(Version(10, 0, 0) > Version(9, 99, 99));
    }

    #[cfg(unix)]
    fn make_exe(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(not(unix))]
    fn make_exe(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    fn exe_name() -> &'static str {
        if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        }
    }

    #[test]
    fn configured_path_wins_and_reports_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let on_path = dir.path().join("bin").join(exe_name());
        make_exe(&on_path);
        let configured = dir.path().join("custom").join("claude");
        make_exe(&configured);
        let path_var = std::env::join_paths([dir.path().join("bin")]).unwrap();

        assert_eq!(
            locate_in(
                Some(configured.to_str().unwrap()),
                Some(&path_var),
                None,
                None
            ),
            Located::Found(configured)
        );
        let missing = dir.path().join("nope");
        assert_eq!(
            locate_in(Some(missing.to_str().unwrap()), Some(&path_var), None, None),
            Located::ConfiguredMissing(missing)
        );
    }

    #[test]
    fn path_then_install_locations() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let native = if cfg!(windows) {
            home.join(".local").join("bin").join("claude.exe")
        } else {
            home.join(".local/bin/claude")
        };
        make_exe(&native);
        let empty_path = std::env::join_paths([dir.path().join("empty")]).unwrap();
        assert_eq!(
            locate_in(None, Some(&empty_path), Some(&home), None),
            Located::Found(native.clone())
        );

        let bin = dir.path().join("bin");
        let on_path = bin.join(exe_name());
        make_exe(&on_path);
        let path_var = std::env::join_paths([bin]).unwrap();
        assert_eq!(
            locate_in(None, Some(&path_var), Some(&home), None),
            Located::Found(on_path)
        );

        let nobody = dir.path().join("nobody");
        // `/usr/local/bin/claude` or Homebrew's may really exist on the machine running this.
        if !install_locations(None, None)
            .iter()
            .any(|p| is_executable(p))
        {
            assert_eq!(
                locate_in(None, Some(&empty_path), Some(&nobody), None),
                Located::NotFound
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_executable_file_on_path_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "not executable").unwrap();
        let home = dir.path().join("home");
        let native = home.join(".local/bin/claude");
        make_exe(&native);
        let path_var = std::env::join_paths([bin]).unwrap();
        assert_eq!(
            locate_in(None, Some(&path_var), Some(&home), None),
            Located::Found(native)
        );
    }

    #[test]
    fn configured_tilde_expands_to_home() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("tools").join("claude");
        make_exe(&exe);
        assert_eq!(
            locate_in(Some("~/tools/claude"), None, Some(dir.path()), None),
            Located::Found(dir.path().join("tools/claude"))
        );
    }
}
