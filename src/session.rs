//! The session of a visitor, in the `sessions` table of Laravel.
//!
//! PHP cannot read these rows, and this program cannot read the rows of PHP: a visitor who was
//! signed in there must sign in again one time.

use std::fs::File;
use std::io::{self, Read};

use rusqlite::{OptionalExtension, params};

use crate::db::Pool;
use crate::http::Request;
use crate::input::Value;
use crate::text::{http_date, now, url_decode, url_encode};

/// Two hours without a request.
pub const LIFETIME: i64 = 7_200;
const COOKIE: &str = "laravel-session";

/// What one request keeps for the next one only.
#[derive(Default)]
pub struct Flash {
    /// The green message.
    pub success: Option<String>,
    /// The first mistake of each field.
    pub errors: Vec<(String, String)>,
    /// The fields of a form with a mistake.
    pub old: Vec<(String, Value)>,
}

/// The session.
pub struct Session {
    id: String,
    /// The row of the old id, to be deleted.
    replaced: Option<String>,
    /// The CSRF token.
    pub token: String,
    /// The person who is signed in.
    pub user: Option<i64>,
    /// The last page.
    pub previous: Option<String>,
    /// The page that needed a sign-in.
    pub intended: Option<String>,
    /// From the request before this one.
    pub now: Flash,
    /// For the next request.
    pub next: Flash,
}

/// Bytes that nobody can guess.
pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// `Str::random()`.
pub fn random_text(length: usize) -> io::Result<String> {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut text = String::with_capacity(length);
    while text.len() < length {
        // Only the numbers below 248 (4 times 62), so that each letter has the same chance.
        let bytes = random::<64>()?.into_iter().filter(|byte| *byte < 248);
        let letters = bytes.map(|byte| LETTERS[usize::from(byte % 62)] as char);
        text.extend(letters.take(length - text.len()));
    }
    Ok(text)
}

/// A cookie, as Laravel writes it.
pub fn cookie(name: &str, value: &str, seconds: i64, for_scripts: bool) -> (&'static str, String) {
    let expires = http_date(if seconds > 0 { now() + seconds } else { 1 });
    let only = if for_scripts { "" } else { " httponly;" };
    let text = format!(
        "{name}={value}; expires={expires}; Max-Age={}; path=/;{only} samesite=lax",
        seconds.max(0)
    );
    ("Set-Cookie", text)
}

impl Session {
    /// The session of the cookie, or a new one.
    pub fn load(db: &Pool, request: &Request) -> Result<Self, crate::Error> {
        let mut session = Self {
            id: String::new(),
            replaced: None,
            token: String::new(),
            user: None,
            previous: None,
            intended: None,
            now: Flash::default(),
            next: Flash::default(),
        };
        if let Some(id) = request.cookie(COOKIE) {
            let payload: Option<String> = db
                .get()
                .prepare_cached("select payload from sessions where id = ? and last_activity > ?")?
                .query_row(params![id, now() - LIFETIME], |row| row.get(0))
                .optional()?;
            if let Some(payload) = payload {
                session.read(&payload);
                session.id = id.into();
            }
        }
        // Also for a row of PHP, which has no token here.
        if session.token.is_empty() {
            session.replace()?;
        }
        Ok(session)
    }

    /// A new id and a new token: nobody can use the ones from before a sign-in.
    pub fn replace(&mut self) -> io::Result<()> {
        let old = std::mem::replace(&mut self.id, random_text(40)?);
        if !old.is_empty() && self.replaced.is_none() {
            self.replaced = Some(old);
        }
        self.token = random_text(40)?;
        Ok(())
    }

    /// Forgets everything.
    pub fn clear(&mut self) -> io::Result<()> {
        self.replace()?;
        self.user = None;
        self.previous = None;
        self.intended = None;
        self.now = Flash::default();
        self.next = Flash::default();
        Ok(())
    }

    fn read(&mut self, payload: &str) {
        for pair in payload.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or_default();
            let value = url_decode(value.as_bytes(), true);
            match name.split_once('.') {
                Some(("error", field)) => self.now.errors.push((field.into(), value)),
                Some(("old", field)) => self.now.old.push((field.into(), Value::Text(value))),
                Some(("null", field)) => self.now.old.push((field.into(), Value::Null)),
                Some(("array", field)) => self.now.old.push((field.into(), Value::Array(1))),
                _ => match name {
                    "token" => self.token = value,
                    "user" => self.user = value.parse().ok(),
                    "previous" => self.previous = Some(value),
                    "intended" => self.intended = Some(value),
                    "success" => self.now.success = Some(value),
                    _ => {}
                },
            }
        }
    }

    fn write(&self) -> String {
        let mut out = String::with_capacity(256);
        let mut put = |name: &str, field: &str, value: &str| {
            out.push_str(if out.is_empty() { "" } else { "&" });
            out.push_str(name);
            out.push_str(field);
            out.push('=');
            url_encode(value, &mut out);
        };
        put("token", "", &self.token);
        if let Some(user) = self.user {
            put("user", "", &user.to_string());
        }
        for (name, value) in [
            ("previous", &self.previous),
            ("intended", &self.intended),
            ("success", &self.next.success),
        ] {
            if let Some(value) = value {
                put(name, "", value);
            }
        }
        // The names of the fields are from the program.
        for (field, message) in &self.next.errors {
            put("error.", field, message);
        }
        for (field, value) in &self.next.old {
            match value {
                Value::Null => put("null.", field, ""),
                Value::Array(_) => put("array.", field, ""),
                Value::Text(text) | Value::Scalar(text) => put("old.", field, text),
            }
        }
        out
    }

    /// Writes the row, as Laravel does for each request. Returns the cookie.
    pub fn save(
        mut self,
        db: &Pool,
        request: &Request,
    ) -> Result<(&'static str, String), crate::Error> {
        let payload = self.write();
        let agent = request.header("user-agent").unwrap_or_default();
        let agent: String = agent.chars().take(500).collect();
        let now = now();
        let clean = random::<1>()?[0] < 5;
        let db = db.get();
        if clean {
            // About 2 requests in 100, as in Laravel. Also empty the write-ahead log: when some
            // connection is always reading, SQLite does not do that by itself.
            db.query_row("pragma wal_checkpoint(restart)", [], |_| Ok(()))?;
            db.prepare_cached("delete from sessions where last_activity <= ?")?
                .execute([now - LIFETIME])?;
        }
        if let Some(old) = self.replaced.take() {
            db.prepare_cached("delete from sessions where id = ?")?
                .execute([old])?;
        }
        db.prepare_cached(
            "insert into sessions (id, user_id, ip_address, user_agent, payload, last_activity)
             values (?, ?, ?, ?, ?, ?)
             on conflict (id) do update set user_id = excluded.user_id,
             ip_address = excluded.ip_address, user_agent = excluded.user_agent,
             payload = excluded.payload, last_activity = excluded.last_activity",
        )?
        .execute(params![
            self.id,
            self.user,
            request.address.to_string(),
            agent,
            payload,
            now
        ])?;
        Ok(cookie(COOKIE, &self.id, LIFETIME, false))
    }
}
