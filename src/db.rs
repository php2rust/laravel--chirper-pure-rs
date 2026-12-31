//! SQLite: a pool of connections, with the settings of the other Rust versions of Chirper.

use std::ops::Deref;
use std::sync::{Condvar, Mutex, PoisonError};

use rusqlite::Connection;

const MAX_CONNECTIONS: usize = 10;
const SETTINGS: &str = "pragma foreign_keys = on; pragma journal_mode = wal; \
    pragma synchronous = normal; pragma busy_timeout = 5000;";

/// Open connections. The last one used is the first one to be used again.
pub struct Pool {
    idle: Mutex<Vec<Connection>>,
    returned: Condvar,
}

impl Pool {
    /// Opens the database, and makes the tables if they are not there.
    pub fn open(path: &str) -> rusqlite::Result<Self> {
        let connect = |_| {
            let connection = Connection::open(path)?;
            connection.execute_batch(SETTINGS)?;
            Ok(connection)
        };
        let idle: Vec<_> = (0..MAX_CONNECTIONS)
            .map(connect)
            .collect::<rusqlite::Result<_>>()?;
        idle[0].execute_batch(include_str!("../schema.sql"))?;
        Ok(Self {
            idle: Mutex::new(idle),
            returned: Condvar::new(),
        })
    }

    /// A connection. It goes back to the pool at the end of its use.
    pub fn get(&self) -> Lease<'_> {
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        let wait = self.returned.wait_while(idle, |idle| idle.is_empty());
        let connection = wait.unwrap_or_else(PoisonError::into_inner).pop();
        Lease(self, connection)
    }
}

/// A connection in use.
pub struct Lease<'a>(&'a Pool, Option<Connection>);

impl Deref for Lease<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.1
            .as_ref()
            .expect("a lease has its connection until its end")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut idle = self.0.idle.lock().unwrap_or_else(PoisonError::into_inner);
        idle.extend(self.1.take());
        drop(idle);
        self.0.returned.notify_one();
    }
}
