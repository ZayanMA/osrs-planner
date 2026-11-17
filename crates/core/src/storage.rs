//! Atomic JSON read/write, shared by settings now and by chats/plans/tracking later. Writes go
//! to `<path>.tmp` then rename over the real file, matching settings.ts's
//! `writeFile(file+".tmp", ...); rename(file+".tmp", file)` so a crash or concurrent read never
//! sees a half-written file.

use crate::error::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::path::Path;

/// Writes `value` as pretty JSON (2-space indent, like `JSON.stringify(x, null, 2)`), creating
/// the parent directory first, and renaming into place once the write is complete.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path(path);
    let body = serde_json::to_string_pretty(value)?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Reads and parses `path` as JSON. Returns `Ok(None)` for a missing file (the caller falls back
/// to defaults, as `getSettings()` does on a missing/unreadable file).
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read_to_string(path) {
        Ok(body) => Ok(Some(serde_json::from_str(&body)?)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn tmp_path(path: &Path) -> std::path::PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    std::path::PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Sample {
        a: u32,
        b: String,
    }

    #[test]
    fn writes_pretty_json_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("sample.json");
        let value = Sample {
            a: 1,
            b: "x".into(),
        };

        write_json_atomic(&path, &value).unwrap();
        assert!(!tmp_path(&path).exists(), "tmp file should be renamed away");

        let body = fs::read_to_string(&path).unwrap();
        assert_eq!(body, "{\n  \"a\": 1,\n  \"b\": \"x\"\n}");

        let read_back: Sample = read_json(&path).unwrap().unwrap();
        assert_eq!(read_back, value);
    }

    #[test]
    fn missing_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        let read: Option<Sample> = read_json(&path).unwrap();
        assert!(read.is_none());
    }
}
