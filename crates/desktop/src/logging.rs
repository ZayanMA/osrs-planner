//! The server's log: everything the app and the server crates log through `tracing` goes to
//! `logs/backend.log` (and to stderr, for running it from a terminal). Each server start begins a
//! new file and keeps the last one as `backend.previous.log`, as the Electron app did.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone)]
pub struct LogFile {
    path: PathBuf,
    file: Arc<Mutex<Option<File>>>,
}

impl LogFile {
    pub fn new(path: PathBuf) -> LogFile {
        LogFile {
            path,
            file: Arc::new(Mutex::new(None)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Starts a new log, keeping the current one as `backend.previous.log`.
    pub fn rotate(&self) -> io::Result<()> {
        let mut file = self.file.lock().unwrap();
        *file = None;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if self.path.exists() {
            std::fs::rename(&self.path, self.path.with_file_name("backend.previous.log"))?;
        }
        *file = Some(File::options().create(true).append(true).open(&self.path)?);
        Ok(())
    }

    /// Writes a line as it is (no timestamp or level), like the backend's own stdout lines.
    pub fn line(&self, text: &str) {
        eprintln!("{text}");
        if let Some(file) = self.file.lock().unwrap().as_mut() {
            let _ = writeln!(file, "{text}");
        }
    }
}

pub struct Writer(LogFile);

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Some(file) = self.0.file.lock().unwrap().as_mut() {
            file.write_all(buf)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.0.file.lock().unwrap().as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogFile {
    type Writer = Writer;
    fn make_writer(&'a self) -> Writer {
        Writer(self.clone())
    }
}

/// Sends `tracing` output to `log` (`RUST_LOG` filters it; info and up by default), and panics too.
pub fn init(log: &LogFile) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,tao=warn,wry=warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(log.clone())
        .try_init();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("{info}");
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_keeps_the_previous_run() {
        let dir = tempfile::tempdir().unwrap();
        let log = LogFile::new(dir.path().join("logs").join("backend.log"));
        log.rotate().unwrap();
        log.line("first run");
        log.rotate().unwrap();
        log.line("second run");
        let read =
            |name: &str| std::fs::read_to_string(dir.path().join("logs").join(name)).unwrap();
        assert_eq!(read("backend.log"), "second run\n");
        assert_eq!(read("backend.previous.log"), "first run\n");
    }
}
