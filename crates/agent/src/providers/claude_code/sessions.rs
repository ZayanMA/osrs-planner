//! Port of the Agent SDK's `deleteSession(id, { dir })`: where Claude Code files a session for a
//! working directory, and deleting it. The SDK reads Claude Code's own on-disk layout; this
//! mirrors that layout as of the SDK the TS backend used (0.3.296):
//! `<config dir>/projects/<sanitized cwd>/<id>.jsonl`, plus a `<id>/` folder beside it for the
//! session's sidecar files (subagent transcripts, tool results).

use std::path::{Path, PathBuf};

/// The SDK's `MAX_SANITIZED_LENGTH`: longer folder names are cut and given a hash suffix.
const MAX_SANITIZED_LENGTH: usize = 200;

/// `CLAUDE_CONFIG_DIR`, else `~/.claude` (the SDK's `getClaudeConfigHomeDir`).
pub fn config_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => std::env::home_dir().map(|h| h.join(".claude")),
    }
}

/// The SDK's `sanitizePath` without the length cap: every UTF-16 code unit that isn't an ASCII
/// letter or digit becomes `-` (so a character outside the BMP becomes `--`, as in JS).
fn replace_non_alphanumeric(path: &str) -> String {
    path.encode_utf16()
        .map(|unit| match char::from_u32(unit as u32) {
            Some(c) if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect()
}

/// JS's `(h << 5) - h + charCode | 0` string hash over UTF-16 code units, then
/// `Math.abs(h).toString(36)`: the suffix the SDK adds to over-long folder names.
fn js_hash_base36(path: &str) -> String {
    let mut h: i32 = 0;
    for unit in path.encode_utf16() {
        h = (h << 5).wrapping_sub(h).wrapping_add(unit as i32);
    }
    // `Math.abs` on a JS number never overflows, even for i32::MIN.
    let mut n = (h as i64).unsigned_abs();
    if n == 0 {
        return "0".into();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

/// The SDK's `sanitizePath`.
pub fn sanitize_path(path: &str) -> String {
    let sanitized = replace_non_alphanumeric(path);
    if sanitized.len() <= MAX_SANITIZED_LENGTH {
        return sanitized;
    }
    format!(
        "{}-{}",
        &sanitized[..MAX_SANITIZED_LENGTH],
        js_hash_base36(path)
    )
}

/// The SDK resolves the directory with `realpath` first (falling back to the path as given).
/// Node's `realpath` returns a plain `C:\...` path on Windows, where Rust's `canonicalize` adds a
/// `\\?\` prefix, so that's taken off again.
fn real_path(dir: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    #[cfg(windows)]
    {
        let s = resolved.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    resolved
}

/// The project folders a session for `dir` may be filed under (the SDK's
/// `getProjectDirCandidates`): the exact sanitized name, and for an over-long path, any folder
/// with the same cut-off prefix (older Claude Code builds hashed long names differently).
///
/// The SDK also looks under the folders of `dir`'s other git worktrees; the planner's session
/// folder is never a git repository, so that part isn't ported.
fn project_dir_candidates(projects: &Path, dir: &Path) -> Vec<PathBuf> {
    let resolved = real_path(dir);
    let resolved = resolved.to_string_lossy();
    let mut out = Vec::new();
    let exact = projects.join(sanitize_path(&resolved));
    if exact.is_dir() {
        out.push(exact.clone());
    }
    let full = replace_non_alphanumeric(&resolved);
    if full.len() > MAX_SANITIZED_LENGTH {
        let fold = |s: &str| {
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s.to_string()
            }
        };
        let prefix = fold(&format!("{}-", &full[..MAX_SANITIZED_LENGTH]));
        if let Ok(entries) = std::fs::read_dir(projects) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() && fold(&name).starts_with(&prefix) && path != exact {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// Claude Code session ids are UUIDs; the SDK refuses anything else before touching the disk
/// (so a crafted id can't name a path outside the projects folder).
fn is_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The SDK's `deleteSession(id, { dir })`: removes `<id>.jsonl` from the first candidate project
/// folder that has a non-empty one, and the `<id>/` folder beside it. Errors, like the SDK, when
/// the id isn't a UUID or there's no such session.
pub fn delete_session(config_dir: &Path, dir: &Path, id: &str) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    if !is_uuid(id) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("Invalid sessionId: {id}"),
        ));
    }
    let projects = config_dir.join("projects");
    for project in project_dir_candidates(&projects, dir) {
        let file = project.join(format!("{id}.jsonl"));
        match std::fs::metadata(&file) {
            Ok(m) if m.len() > 0 => {}
            Ok(_) => continue,
            Err(e) if e.kind() == ErrorKind::NotFound || e.kind() == ErrorKind::NotADirectory => {
                continue;
            }
            Err(e) => return Err(e),
        }
        remove_file_force(&file)?;
        remove_dir_force(&project.join(id))?;
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::NotFound,
        format!(
            "Session {id} not found in project directory for {}",
            dir.display()
        ),
    ))
}

/// `rm(path, { force: true })`: already gone is fine.
fn remove_file_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// `rm(path, { recursive: true, force: true })`.
fn remove_dir_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_like_claude_code() {
        // The folder a real run created for this path (recorded for #90).
        assert_eq!(
            sanitize_path("/tmp/claude-1000/-home-zayan/scratchpad/rec/sessiondir"),
            "-tmp-claude-1000--home-zayan-scratchpad-rec-sessiondir"
        );
        assert_eq!(sanitize_path(r"C:\Users\me\data"), "C--Users-me-data");
        // A character outside the BMP is two UTF-16 code units, so two dashes.
        assert_eq!(sanitize_path("/a\u{1F600}b"), "-a--b");
    }

    #[test]
    fn long_paths_get_a_js_hash_suffix() {
        // `Math.abs(hash("abc")).toString(36)` in JS: hash("abc") = 96354.
        assert_eq!(js_hash_base36("abc"), "22ci");
        assert_eq!(js_hash_base36(""), "0");
        let long = format!("/{}", "x".repeat(250));
        let out = sanitize_path(&long);
        assert!(out.starts_with(&format!("-{}", "x".repeat(199))));
        assert_eq!(out.len(), 200 + 1 + js_hash_base36(&long).len());
    }

    #[test]
    fn deletes_the_transcript_and_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        let cwd = tmp.path().join("data").join("claude-code");
        std::fs::create_dir_all(&cwd).unwrap();
        let project = config
            .join("projects")
            .join(sanitize_path(&real_path(&cwd).to_string_lossy()));
        let id = "250dd7ad-f240-4690-b069-af1ff09a5521";
        std::fs::create_dir_all(project.join(id).join("subagents")).unwrap();
        std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
        let other = "11111111-2222-3333-4444-555555555555";
        std::fs::write(project.join(format!("{other}.jsonl")), "{}\n").unwrap();

        delete_session(&config, &cwd, id).unwrap();
        assert!(!project.join(format!("{id}.jsonl")).exists());
        assert!(!project.join(id).exists());
        assert!(project.join(format!("{other}.jsonl")).exists());

        // Gone already, or never a UUID: errors the caller ignores.
        assert!(delete_session(&config, &cwd, id).is_err());
        assert!(delete_session(&config, &cwd, "../../etc/passwd").is_err());
    }

    #[test]
    fn uuid_check() {
        assert!(is_uuid("250dd7ad-f240-4690-b069-af1ff09a5521"));
        assert!(!is_uuid("250dd7ad-f240-4690-b069-af1ff09a552"));
        assert!(!is_uuid("250dd7ad/f240-4690-b069-af1ff09a5521"));
    }
}
