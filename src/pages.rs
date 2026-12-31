//! The pages: the templates and their values.

use std::fmt::Write;
use std::time::Duration;

use crate::Error;
use crate::http::reason;
use crate::input::Value;
use crate::session::Session;
use crate::template::{Template, Values};
use crate::text::{ago, escape, now, read_sql_date, url_encode};

/// A chirp of the first page, with its author.
pub struct Chirp {
    /// Its number.
    pub id: i64,
    /// The author.
    pub user_id: i64,
    /// The text.
    pub message: String,
    /// As in the database.
    pub created_at: Option<String>,
    /// As in the database.
    pub updated_at: Option<String>,
    /// The name of the author.
    pub name: String,
    /// The address of the author, for the picture.
    pub email: String,
}

/// All the templates.
pub struct Pages {
    layout: Template,
    home: Template,
    chirp: Template,
    edit: Template,
    login: Template,
    register: Template,
    error: Template,
    plain_error: Template,
    redirect: Template,
    up: Template,
}

/// Writes a text, if there is a place for it. The result tells if there is a text.
fn put(out: Option<&mut String>, text: Option<&str>) -> Result<bool, Error> {
    if let (Some(out), Some(text)) = (out, text) {
        escape(text, out);
    }
    Ok(text.is_some())
}

fn error<'a>(session: &'a Session, field: &str) -> Option<&'a str> {
    let error = session.now.errors.iter().find(|error| error.0 == field)?;
    Some(&error.1)
}

/// `old($field, $default)`.
fn old<'a>(session: &'a Session, field: &str, default: &'a str) -> Result<&'a str, Error> {
    match session.now.old.iter().find(|old| old.0 == field) {
        None => Ok(default),
        Some((_, Value::Array(_))) => Err(Error::Server(format!("{field} is an array"))),
        Some((_, value)) => Ok(value.text().unwrap_or_default()),
    }
}

/// Renders a template that cannot fail.
fn simple(template: &Template, value: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let values: &mut Values<'_> = &mut |name, out| put(out, Some(&value(name)));
    // Only the values can fail, and these do not.
    _ = template.render(&mut out, values);
    out
}

impl Pages {
    /// Reads the templates, which are in the program.
    pub fn new() -> Self {
        macro_rules! template {
            ($name:literal) => {
                Template::new(include_str!(concat!("../templates/", $name, ".html")))
            };
        }
        Self {
            layout: template!("layout"),
            home: template!("home"),
            chirp: template!("chirp"),
            edit: template!("edit"),
            login: template!("login"),
            register: template!("register"),
            error: template!("error"),
            plain_error: template!("plain_error"),
            redirect: template!("redirect"),
            up: template!("up"),
        }
    }

    /// The frame of all the pages, with the content in it.
    pub fn frame(
        &self,
        site: &str,
        title: &str,
        user: Option<&str>,
        session: &Session,
        content: &dyn Fn(&mut String) -> Result<(), Error>,
    ) -> Result<String, Error> {
        let mut page = String::with_capacity(96 * 1_024);
        self.layout.render(&mut page, &mut |name, out| match name {
            "site" => put(out, Some(site)),
            "title" => put(out, Some(title)),
            "token" => put(out, Some(&session.token)),
            "user" => put(out, user),
            "success" => put(out, session.now.success.as_deref()),
            _ => {
                if let Some(out) = out {
                    content(out)?;
                }
                Ok(true)
            }
        })?;
        Ok(page)
    }

    /// The first page.
    pub fn home(
        &self,
        out: &mut String,
        session: &Session,
        user: Option<i64>,
        chirps: &[Chirp],
    ) -> Result<(), Error> {
        let old = old(session, "message", "")?;
        let now = now();
        self.home.render(out, &mut |name, out| match (name, out) {
            ("chirps", Some(out)) => {
                for chirp in chirps {
                    self.chirp(out, session, user == Some(chirp.user_id), chirp, now)?;
                }
                Ok(true)
            }
            ("token", out) => put(out, Some(&session.token)),
            ("old", out) => put(out, Some(old)),
            ("error", out) => put(out, error(session, "message")),
            _ => Ok(!chirps.is_empty()),
        })
    }

    fn chirp(
        &self,
        out: &mut String,
        session: &Session,
        is_owner: bool,
        chirp: &Chirp,
        now: i64,
    ) -> Result<(), Error> {
        let time = |date: &Option<String>| {
            let time = date.as_deref().and_then(read_sql_date);
            time.ok_or_else(|| Error::Server(format!("chirp {} has no correct date", chirp.id)))
        };
        let (created, updated) = (time(&chirp.created_at)?, time(&chirp.updated_at)?);
        self.chirp.render(out, &mut |name, out| {
            match (name, out) {
                ("owner", _) => return Ok(is_owner),
                ("edited", _) => return Ok(updated > created + 5),
                ("avatar", Some(out)) => url_encode(&chirp.email, out),
                ("ago", Some(out)) => ago(created, now, out),
                ("id", Some(out)) => _ = write!(out, "{}", chirp.id),
                ("name", out) => return put(out, Some(&chirp.name)),
                ("message", out) => return put(out, Some(&chirp.message)),
                (_, out) => return put(out, Some(&session.token)),
            }
            Ok(true)
        })
    }

    /// The page to change a chirp.
    pub fn edit(
        &self,
        out: &mut String,
        session: &Session,
        id: i64,
        message: &str,
    ) -> Result<(), Error> {
        let old = old(session, "message", message)?;
        self.edit.render(out, &mut |name, out| match name {
            "id" => put(out, Some(&id.to_string())),
            "token" => put(out, Some(&session.token)),
            "old" => put(out, Some(old)),
            _ => put(out, error(session, "message")),
        })
    }

    /// The page to sign in.
    pub fn login(&self, out: &mut String, session: &Session) -> Result<(), Error> {
        Self::form(&self.login, out, session)
    }

    /// The page to make an account.
    pub fn register(&self, out: &mut String, session: &Session) -> Result<(), Error> {
        Self::form(&self.register, out, session)
    }

    fn form(template: &Template, out: &mut String, session: &Session) -> Result<(), Error> {
        template.render(out, &mut |name, out| match name.split_once('.') {
            Some(("old", field)) => put(out, Some(old(session, field, "")?)),
            Some((_, field)) => put(out, error(session, field)),
            None => put(out, Some(&session.token)),
        })
    }

    /// Laravel's page for an error.
    pub fn error(&self, status: u16, message: &str) -> String {
        simple(&self.error, |name| match name {
            "status" => status.to_string(),
            "title" => reason(status).into(),
            _ => message.into(),
        })
    }

    /// Symfony's page for an error, which Laravel uses when it has no page of its own.
    pub fn plain_error(&self, status: u16) -> String {
        simple(&self.plain_error, |name| match name {
            "status" => status.to_string(),
            _ => reason(status).into(),
        })
    }

    /// The page that a browser shows for a moment when it goes to another address.
    pub fn redirect(&self, url: &str) -> String {
        simple(&self.redirect, |_| url.into())
    }

    /// The page for programs that check if the application works.
    pub fn up(&self, time: Duration) -> String {
        simple(&self.up, |_| time.as_millis().to_string())
    }
}
