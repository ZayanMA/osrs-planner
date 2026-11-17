//! A small pool of read-only connections, for the HTTP routes and tools that read `wiki.db`
//! outside `wiki_query` (quest pages, the wiki map, search — `backend/src/wiki/local.ts`,
//! `graph.ts`, `quests.ts` each open their own `DatabaseSync` today). Opening a SQLite connection
//! isn't free (file open, WAL/schema checks, the busy-timeout pragma), so idle connections are
//! kept around up to `capacity` instead of reopened per request.
//!
//! Not a hard concurrency limit: a request that arrives when the pool is empty opens a fresh
//! connection rather than waiting, since SQLite readers don't contend for a slot the way, say,
//! Postgres connections do — only `capacity` idle ones are kept warm afterwards.

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::Connection;

use crate::db::read_db;
use crate::error::Result;

pub struct ReadPool {
    path: PathBuf,
    capacity: usize,
    idle: Mutex<VecDeque<Connection>>,
}

impl ReadPool {
    pub fn new(path: impl Into<PathBuf>, capacity: usize) -> Self {
        Self {
            path: path.into(),
            capacity,
            idle: Mutex::new(VecDeque::new()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Borrows a connection, opening one if none are idle. Returned to the pool on drop (unless
    /// the pool is already at capacity, in which case it's just closed).
    pub fn get(&self) -> Result<PooledConnection<'_>> {
        if let Some(conn) = self.idle.lock().unwrap().pop_front() {
            return Ok(PooledConnection {
                conn: Some(conn),
                pool: self,
            });
        }
        let conn = read_db(&self.path)?;
        Ok(PooledConnection {
            conn: Some(conn),
            pool: self,
        })
    }
}

pub struct PooledConnection<'a> {
    conn: Option<Connection>,
    pool: &'a ReadPool,
}

impl Deref for PooledConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("connection taken before drop")
    }
}

impl DerefMut for PooledConnection<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("connection taken before drop")
    }
}

impl Drop for PooledConnection<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let mut idle = self.pool.idle.lock().unwrap();
            if idle.len() < self.pool.capacity {
                idle.push_back(conn);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::WikiDbWriter;
    use crate::types::PageRecord;

    fn sample_db() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        writer
            .write(&PageRecord {
                title: "Varrock".to_string(),
                folder: "locations".to_string(),
                ..Default::default()
            })
            .unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();
        dir
    }

    #[test]
    fn reuses_a_returned_connection() {
        let dir = sample_db();
        let pool = ReadPool::new(crate::db::db_path(dir.path()), 2);

        let title: String = {
            let conn = pool.get().unwrap();
            conn.query_row("SELECT title FROM pages", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(title, "Varrock");
        // The connection should have gone back to the idle queue, not been closed.
        assert_eq!(pool.idle.lock().unwrap().len(), 1);

        let _reused = pool.get().unwrap();
        assert_eq!(pool.idle.lock().unwrap().len(), 0);
    }

    #[test]
    fn caps_idle_connections_at_capacity() {
        let dir = sample_db();
        let pool = ReadPool::new(crate::db::db_path(dir.path()), 1);
        let a = pool.get().unwrap();
        let b = pool.get().unwrap();
        drop(a);
        drop(b);
        // Only `capacity` (1) idle connections are kept; the second drop's connection is just closed.
        assert_eq!(pool.idle.lock().unwrap().len(), 1);
    }
}
