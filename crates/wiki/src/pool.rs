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
