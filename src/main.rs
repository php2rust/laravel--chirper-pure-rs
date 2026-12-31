//! Chirper, the demo application of the Laravel Bootcamp, in Rust without a framework.
//!
//! The only package is `rusqlite`. The behaviour was recorded from the Laravel application with
//! rust-anything, and this program gives the same answers.

mod bcrypt;
mod db;
mod email;
mod http;
mod input;
mod pages;
mod session;
mod template;
mod text;
mod unicode;
mod validation;

use std::collections::HashMap;
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::db::Pool;
use crate::http::{Body, Request, Response, reason};
use crate::input::{Input, Value};
use crate::pages::{Chirp, Pages};
use crate::session::{LIFETIME, Session, cookie, random, random_text};
use crate::text::{json_string, now, sql_date, url_decode};
use crate::validation::{Errors, Rule};

/// `remember_web_` and a hash that Laravel makes from the name of a class.
const REMEMBER_COOKIE: &str = "remember_web_59ba36addc2b2f9401580f014c7f58ea4e30989d";
/// 400 days.
const REMEMBER: i64 = 400 * 86_400;
/// A failed sign-in takes this time or more, so the time does not tell who has an account.
const FAILED_LOGIN: Duration = Duration::from_millis(200);

/// Why there is no normal answer.
#[derive(Debug)]
pub enum Error {
    /// `abort($status, $message)`
    Http(u16, String),
    /// The page is for signed-in people.
    SignInFirst,
    /// The page is for people who are not signed in.
    SignedIn,
    /// The form has mistakes.
    Invalid(Errors),
    /// The text is for the log only.
    Server(String),
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Server(error.to_string())
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Server(error.to_string())
    }
}

struct App {
    db: Pool,
    pages: Pages,
    files: HashMap<String, (&'static str, &'static [u8])>,
    bcrypt_cost: u32,
}

/// What a path is for.
#[derive(Clone, Copy)]
enum Route<'a> {
    Home,
    Login,
    Register,
    Logout,
    Chirps,
    Chirp(&'a str),
    EditChirp(&'a str),
    Up,
    Storage,
}

impl<'a> Route<'a> {
    /// The route of a path, and its methods.
    fn find(path: &'a str) -> Option<(Self, &'static [&'static str])> {
        let path = path
            .strip_prefix("/index.php")
            .filter(|rest| rest.is_empty())
            .unwrap_or(path);
        let parts: Vec<_> = path.trim_matches('/').split('/').collect();
        Some(match parts[..] {
            [""] => (Self::Home, &["GET", "HEAD"]),
            ["login"] => (Self::Login, &["GET", "HEAD", "POST"]),
            ["register"] => (Self::Register, &["GET", "HEAD", "POST"]),
            ["logout"] => (Self::Logout, &["POST"]),
            ["chirps"] => (Self::Chirps, &["POST"]),
            ["chirps", id] if !id.is_empty() => (Self::Chirp(id), &["PUT", "DELETE"]),
            ["chirps", id, "edit"] if !id.is_empty() => (Self::EditChirp(id), &["GET", "HEAD"]),
            ["up"] => (Self::Up, &["GET", "HEAD"]),
            ["storage", _, ..] => (Self::Storage, &["GET", "HEAD", "PUT"]),
            _ => return None,
        })
    }
}

fn page(status: u16, html: String) -> Response {
    Response {
        status,
        headers: vec![
            ("Content-Type", "text/html; charset=utf-8".into()),
            ("Cache-Control", "no-cache, private".into()),
        ],
        body: Body::Page(html),
    }
}

fn json(status: u16, text: String) -> Response {
    let mut response = page(status, text);
    response.headers[0].1 = "application/json".into();
    response
}

/// Whether the visitor is a program that wants JSON: `$request->expectsJson()`.
fn expects_json(request: &Request) -> bool {
    let accept = request
        .header("accept")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut best = ("", 0.0);
    for item in accept.split(',') {
        let mut parts = item.split(';').map(str::trim);
        let kind = parts.next().unwrap_or_default();
        let quality = parts
            .find_map(|part| part.strip_prefix("q=")?.parse().ok())
            .unwrap_or(1.0);
        if !kind.is_empty() && quality > best.1 {
            best = (kind, quality);
        }
    }
    let is_ajax = request.header("x-requested-with") == Some("XMLHttpRequest");
    let takes_all = matches!(best.0, "" | "*/*" | "*");
    let is_json = best.0.contains("/json") || best.0.contains("+json");
    is_json || (is_ajax && takes_all && request.header("x-pjax").is_none())
}

/// The method, or the one that a form gives in `_method`. Nothing: it is not a word.
fn method(request: &Request, input: &Input) -> Option<String> {
    let method = request.method.to_ascii_uppercase();
    if method != "POST" {
        return Some(method);
    }
    let other = request
        .header("x-http-method-override")
        .or(input.get("_method").text());
    let other = other.unwrap_or("POST").to_ascii_uppercase();
    let is_word = !other.is_empty() && other.bytes().all(|byte| byte.is_ascii_uppercase());
    is_word.then_some(other)
}

/// Compares all the bytes, so the time does not tell where the first wrong one is.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |wrong, (a, b)| wrong | a ^ b)
            == 0
}

struct User {
    id: i64,
    name: String,
    password: String,
    remember_token: Option<String>,
}

impl User {
    fn find(
        db: &Connection,
        column: &str,
        value: &dyn rusqlite::ToSql,
    ) -> Result<Option<Self>, Error> {
        let sql =
            format!("select id, name, password, remember_token from users where {column} = ?");
        let read = |row: &Row<'_>| {
            Ok(Self {
                id: row.get(0)?,
                name: row.get(1)?,
                password: row.get(2)?,
                remember_token: row.get(3)?,
            })
        };
        Ok(db
            .prepare_cached(&sql)?
            .query_row([value], read)
            .optional()?)
    }
}

/// One request to a page with a session.
struct Visit<'a> {
    app: &'a App,
    request: &'a Request,
    input: Input,
    /// The one of a form counts more than the one of the request.
    method: &'a str,
    /// Such as `http://example.com`.
    site: &'a str,
    session: Session,
    user: Option<User>,
    /// For the "remember me" cookie.
    cookies: Vec<(&'static str, String)>,
}

impl App {
    fn answer(&self, request: &Request) -> Response {
        let start = Instant::now();
        let host = request
            .header("host")
            .unwrap_or("localhost")
            .to_ascii_lowercase();
        let known = |byte: u8| byte.is_ascii_alphanumeric() || b"-.:[]_".contains(&byte);
        if host.is_empty() || !host.bytes().all(known) {
            return self.refuse(400);
        }
        let site = format!("http://{host}");
        let raw_path = request.target.split('?').next().unwrap_or_default();
        let path = url_decode(raw_path.as_bytes(), false);
        if matches!(&*request.method, "GET" | "HEAD")
            && let Some((kind, file)) = self.files.get(&path)
        {
            return Response {
                status: 200,
                headers: vec![("Content-Type", (*kind).into())],
                body: Body::File(file),
            };
        }
        let input = Input::read(request);
        let Some(method) = method(request, &input) else {
            return self.refuse(400);
        };
        let Some((route, methods)) = Route::find(&path) else {
            let name = raw_path.trim_matches('/');
            return self.error(
                request,
                404,
                &format!("The route {name} could not be found."),
            );
        };
        if !methods.contains(&&*method) {
            if method == "OPTIONS" {
                let mut response = page(200, String::new());
                response.headers.push(("Allow", methods.join(",")));
                return response;
            }
            let (name, methods) = (raw_path.trim_matches('/'), methods.join(", "));
            let message = format!(
                "The {method} method is not supported for route {}. Supported methods: {methods}.",
                if name.is_empty() { "/" } else { name },
            );
            let mut response = self.error(request, 405, &message);
            response.headers.push(("Allow", methods));
            return response;
        }
        match route {
            Route::Up => page(200, self.pages.up(start.elapsed())),
            Route::Storage => self.error(request, 404, ""),
            _ => self
                .visit(request, input, &site, &method, route)
                .unwrap_or_else(|error| {
                    // Even the session does not work.
                    self.failure(request, &site, None, error)
                }),
        }
    }

    /// The answer for a request that is not correct HTTP.
    fn refuse(&self, status: u16) -> Response {
        page(status, self.pages.plain_error(status))
    }

    /// A page or JSON for an error.
    fn error(&self, request: &Request, status: u16, message: &str) -> Response {
        if expects_json(request) {
            let mut text = String::from("{\n    \"message\": ");
            json_string(message, false, &mut text);
            text.push_str("\n}");
            return json(status, text);
        }
        if status == 405 {
            return self.refuse(status);
        }
        let shown = if status == 403 {
            message
        } else {
            reason(status)
        };
        page(status, self.pages.error(status, shown))
    }

    fn redirect(&self, url: &str) -> Response {
        let mut response = page(302, self.pages.redirect(url));
        response.headers.push(("Location", url.into()));
        response
    }

    /// The answer for an error. Some need the session.
    fn failure(
        &self,
        request: &Request,
        site: &str,
        visit: Option<&mut Visit<'_>>,
        error: Error,
    ) -> Response {
        match (error, visit) {
            (Error::Http(status, message), _) => self.error(request, status, &message),
            (Error::SignedIn, _) => self.redirect(site),
            (Error::SignInFirst, Some(visit)) => {
                if expects_json(request) {
                    return json(401, "{\"message\":\"Unauthenticated.\"}".into());
                }
                let is_get = visit.method == "GET";
                let url = if is_get { visit.url() } else { visit.back() };
                visit.session.intended = Some(url);
                self.redirect(&format!("{site}/login"))
            }
            (Error::Invalid(errors), Some(visit)) => {
                if expects_json(request) {
                    return json(422, errors.json());
                }
                visit.keep(errors, &["name", "email", "message"]);
                self.redirect(&visit.back())
            }
            (error, _) => {
                eprintln!("{} {}: {error:?}", request.method, request.target);
                self.error(request, 500, "Server Error")
            }
        }
    }

    /// A request to a page with a session: Laravel's middleware group `web`.
    fn visit(
        &self,
        request: &Request,
        input: Input,
        site: &str,
        method: &str,
        route: Route<'_>,
    ) -> Result<Response, Error> {
        let mut visit = Visit {
            app: self,
            request,
            input,
            method,
            site,
            session: Session::load(&self.db, request)?,
            user: None,
            cookies: Vec::new(),
        };
        let has_token = matches!(method, "GET" | "HEAD") || visit.has_token();
        let mut response = if has_token {
            let result = visit.load_user().and_then(|()| visit.run(route));
            result.unwrap_or_else(|error| self.failure(request, site, Some(&mut visit), error))
        } else {
            self.error(request, 419, "CSRF token mismatch.")
        };
        let is_ajax = request.header("x-requested-with") == Some("XMLHttpRequest");
        let is_early = ["purpose", "sec-purpose", "x-moz"].iter().any(|name| {
            let value = request.header(name).unwrap_or_default();
            value.to_ascii_lowercase().starts_with("prefetch")
        });
        if method == "GET" && !is_ajax && !is_early {
            visit.session.previous = Some(visit.url());
        }
        response.headers.append(&mut visit.cookies);
        if has_token {
            let token = &visit.session.token;
            response
                .headers
                .push(cookie("XSRF-TOKEN", token, LIFETIME, true));
        }
        response
            .headers
            .push(visit.session.save(&self.db, request)?);
        Ok(response)
    }
}

impl Visit<'_> {
    /// The address of this page.
    fn url(&self) -> String {
        let (path, query) = self
            .request
            .target
            .split_once('?')
            .unwrap_or((&self.request.target, ""));
        let mark = if query.is_empty() { "" } else { "?" };
        format!("{}{}{mark}{query}", self.site, path.trim_end_matches('/'))
    }

    /// `url()->previous()`.
    fn back(&self) -> String {
        match self.request.header("referer").filter(|url| !url.is_empty()) {
            Some(url) if url.starts_with("http://") || url.starts_with("https://") => url.into(),
            Some(path) => format!("{}/{}", self.site, path.trim_matches('/')),
            None => self
                .session
                .previous
                .clone()
                .unwrap_or_else(|| self.site.into()),
        }
    }

    fn has_token(&self) -> bool {
        let field = self.input.get("_token");
        let sent = match field {
            Value::Null => ["x-csrf-token", "x-xsrf-token"]
                .iter()
                .find_map(|name| self.request.header(name).filter(|value| !value.is_empty())),
            Value::Text(text) => Some(&**text),
            Value::Scalar(_) | Value::Array(_) => None,
        };
        sent.is_some_and(|sent| same_secret(sent, &self.session.token))
    }

    /// The person of the session, or of the "remember me" cookie.
    fn load_user(&mut self) -> Result<(), Error> {
        let db = &self.app.db;
        if let Some(id) = self.session.user {
            self.user = User::find(&db.get(), "id", &id)?;
        }
        if self.user.is_none()
            && let Some((id, token)) = self
                .request
                .cookie(REMEMBER_COOKIE)
                .and_then(|value| value.split_once('|'))
            && let Ok(id) = id.parse::<i64>()
            && let Some(user) = User::find(&db.get(), "id", &id)?
            && let Some(known) = user.remember_token.as_deref()
            && !known.is_empty()
            && same_secret(known, token)
        {
            self.session.replace()?;
            self.session.user = Some(id);
            self.user = Some(user);
        }
        Ok(())
    }

    /// The controllers.
    fn run(&mut self, route: Route<'_>) -> Result<Response, Error> {
        let is_post = self.method == "POST";
        match route {
            Route::Home => return self.home(),
            Route::Login | Route::Register if self.user.is_some() => return Err(Error::SignedIn),
            Route::Login if is_post => return self.login(),
            Route::Login => return self.page("Sign In", |pages, out, data| pages.login(out, data)),
            Route::Register if is_post => return self.register(),
            Route::Register => {
                return self.page("Register", |pages, out, data| pages.register(out, data));
            }
            _ => {}
        }
        let user = self.user.as_ref().ok_or(Error::SignInFirst)?.id;
        match route {
            Route::Logout => self.logout(user),
            Route::Chirps => self.store(user),
            Route::Chirp(id) if self.method == "PUT" => self.update(user, id),
            Route::Chirp(id) => self.destroy(user, id),
            Route::EditChirp(id) => self.edit(user, id),
            _ => Err(Error::Http(404, String::new())),
        }
    }

    fn done(&mut self, url: &str, message: &str) -> Result<Response, Error> {
        self.session.next.success = Some(message.into());
        Ok(self.app.redirect(url))
    }

    /// Keeps the mistakes and the fields of a form for the next page.
    fn keep(&mut self, errors: Errors, fields: &[&str]) {
        let next = &mut self.session.next;
        for (field, mut messages) in errors.0 {
            next.errors.push((field.into(), messages.swap_remove(0)));
        }
        for field in fields.iter().filter(|field| self.input.has(field)) {
            next.old
                .push(((*field).into(), self.input.get(field).clone()));
        }
    }

    /// A page with the frame around it.
    fn page(
        &self,
        title: &str,
        content: impl Fn(&Pages, &mut String, &Session) -> Result<(), Error>,
    ) -> Result<Response, Error> {
        let pages = &self.app.pages;
        let user = self.user.as_ref().map(|user| &*user.name);
        let html = pages.frame(self.site, title, user, &self.session, &|out| {
            content(pages, out, &self.session)
        })?;
        Ok(page(200, html))
    }

    fn home(&self) -> Result<Response, Error> {
        let read = |row: &Row<'_>| {
            Ok(Chirp {
                id: row.get(0)?,
                user_id: row.get(1)?,
                message: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
                name: row.get(5)?,
                email: row.get(6)?,
            })
        };
        let chirps = self
            .app
            .db
            .get()
            .prepare_cached(
                "select c.id, c.user_id, c.message, c.created_at, c.updated_at, u.name, u.email
                 from chirps c join users u on u.id = c.user_id
                 order by c.created_at desc limit 50",
            )?
            .query_map([], read)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let user = self.user.as_ref().map(|user| user.id);
        self.page("Home Feed", |pages, out, session| {
            pages.home(out, session, user, &chirps)
        })
    }

    /// The text of a chirp of this person.
    fn own_chirp(&self, user: i64, id: &str) -> Result<(i64, String), Error> {
        // As text, as Laravel does: SQLite finds chirp 1 also for `01` or `1.0`.
        let found: Option<(i64, i64, String)> = self
            .app
            .db
            .get()
            .prepare_cached("select id, user_id, message from chirps where id = ? limit 1")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        let Some((chirp, owner, message)) = found else {
            let message = format!("No query results for model [App\\Models\\Chirp] {id}");
            return Err(Error::Http(404, message));
        };
        if owner != user {
            return Err(Error::Http(403, "Unauthorized".into()));
        }
        Ok((chirp, message))
    }

    /// The field `message`, when it is correct.
    fn message(&self) -> Result<&str, Errors> {
        let value = self.input.get("message");
        let mut errors = Errors::default();
        errors.check(
            "message",
            value,
            &[Rule::Required, Rule::String, Rule::Max(255)],
        );
        value.text().filter(|_| errors.0.is_empty()).ok_or(errors)
    }

    fn store(&mut self, user: i64) -> Result<Response, Error> {
        let message = self.message().map_err(|mut errors| {
            // The application has its own words for these two.
            for text in errors.0.iter_mut().flat_map(|error| &mut error.1) {
                if text.ends_with("is required.") {
                    *text = "Please write something to chirp!".into();
                } else if !text.ends_with("must be a string.") {
                    *text = "Chirps must be 255 characters or less.".into();
                }
            }
            Error::Invalid(errors)
        })?;
        let now = sql_date(now());
        self.app
            .db
            .get()
            .prepare_cached(
                "insert into chirps (user_id, message, created_at, updated_at) values (?, ?, ?, ?)",
            )?
            .execute(params![user, message, now, now])?;
        self.done(self.site, "Your chirp has been posted!")
    }

    fn edit(&self, user: i64, id: &str) -> Result<Response, Error> {
        let (id, message) = self.own_chirp(user, id)?;
        self.page("Edit Chirp", |pages, out, session| {
            pages.edit(out, session, id, &message)
        })
    }

    fn update(&mut self, user: i64, id: &str) -> Result<Response, Error> {
        let (id, old) = self.own_chirp(user, id)?;
        let message = self.message().map_err(Error::Invalid)?;
        // The same text is not a change, so the date stays.
        if message != old {
            self.app
                .db
                .get()
                .prepare_cached("update chirps set message = ?, updated_at = ? where id = ?")?
                .execute(params![message, sql_date(now()), id])?;
        }
        self.done(self.site, "Chirp updated!")
    }

    fn destroy(&mut self, user: i64, id: &str) -> Result<Response, Error> {
        let (id, _) = self.own_chirp(user, id)?;
        self.app
            .db
            .get()
            .prepare_cached("delete from chirps where id = ?")?
            .execute([id])?;
        self.done(self.site, "Chirp deleted!")
    }

    fn hash(&self, password: &str) -> Result<String, Error> {
        if password.contains('\0') {
            return Err(Error::Server(
                "a bcrypt password cannot have a zero byte".into(),
            ));
        }
        Ok(bcrypt::hash(password, &random()?, self.app.bcrypt_cost))
    }

    fn register(&mut self) -> Result<Response, Error> {
        let field = |name| self.input.get(name);
        let (name, email, password) = (field("name"), field("email"), field("password"));
        let mut errors = Errors::default();
        errors.check(
            "name",
            name,
            &[Rule::Required, Rule::String, Rule::Max(255)],
        );
        errors.check(
            "email",
            email,
            &[Rule::Required, Rule::String, Rule::Email, Rule::Max(255)],
        );
        if let Some(email) = email.text().filter(|_| !errors.has("email"))
            && User::find(&self.app.db.get(), "email", &email)?.is_some()
        {
            errors.add("email", "The email has already been taken.");
        }
        let confirmed = Rule::Confirmed(field("password_confirmation"));
        errors.check(
            "password",
            password,
            &[Rule::Required, Rule::String, Rule::Min(8), confirmed],
        );
        let (Some(name), Some(email), Some(password)) =
            (name.text(), email.text(), password.text())
        else {
            return Err(Error::Invalid(errors));
        };
        if !errors.0.is_empty() {
            return Err(Error::Invalid(errors));
        }
        let hash = self.hash(password)?;
        let now = sql_date(now());
        let user = {
            let db = self.app.db.get();
            db.prepare_cached(
                "insert into users (name, email, password, created_at, updated_at)
                 values (?, ?, ?, ?, ?)",
            )?
            .execute(params![name, email, hash, now, now])?;
            db.last_insert_rowid()
        };
        self.session.replace()?;
        self.session.user = Some(user);
        self.done(self.site, "Welcome to Chirper!")
    }

    fn login(&mut self) -> Result<Response, Error> {
        let start = Instant::now();
        let (email, password) = (self.input.get("email"), self.input.get("password"));
        let mut errors = Errors::default();
        errors.check("email", email, &[Rule::Required, Rule::Email]);
        errors.check("password", password, &[Rule::Required]);
        let Some(email) = email.text().filter(|_| errors.0.is_empty()) else {
            return Err(Error::Invalid(errors));
        };
        let user = User::find(&self.app.db.get(), "email", &email)?;
        let correct = match (&user, password.text()) {
            (Some(user), Some(password)) if bcrypt::cost(&user.password).is_some() => {
                bcrypt::verify(password, &user.password).then_some((user, password))
            }
            (None, _) => None,
            _ => {
                return Err(Error::Server(
                    "this password or its hash is not for bcrypt".into(),
                ));
            }
        };
        let Some((user, password)) = correct else {
            thread::sleep(FAILED_LOGIN.saturating_sub(start.elapsed()));
            errors.add(
                "email",
                "The provided credentials do not match our records.",
            );
            self.keep(errors, &["email"]);
            return Ok(self.app.redirect(&self.back()));
        };
        if bcrypt::cost(&user.password) != Some(self.app.bcrypt_cost) {
            self.app
                .db
                .get()
                .prepare_cached("update users set password = ?, updated_at = ? where id = ?")?
                .execute(params![self.hash(password)?, sql_date(now()), user.id])?;
        }
        if self.input.is_on("remember") {
            let token = match user.remember_token.as_deref() {
                Some(token) if !token.is_empty() => token.into(),
                _ => self.new_remember_token(user.id)?,
            };
            let value = format!("{}|{token}", user.id);
            self.cookies
                .push(cookie(REMEMBER_COOKIE, &value, REMEMBER, false));
        }
        self.session.user = Some(user.id);
        self.session.replace()?;
        let url = self
            .session
            .intended
            .take()
            .unwrap_or_else(|| self.site.into());
        self.done(&url, "Welcome back!")
    }

    fn new_remember_token(&self, user: i64) -> Result<String, Error> {
        let token = random_text(60)?;
        let sql = "update users set remember_token = ? where id = ?";
        self.app
            .db
            .get()
            .prepare_cached(sql)?
            .execute(params![token, user])?;
        Ok(token)
    }

    fn logout(&mut self, user: i64) -> Result<Response, Error> {
        if self.request.cookie(REMEMBER_COOKIE).is_some() {
            self.cookies.push(cookie(REMEMBER_COOKIE, "", 0, false));
        }
        let token = self.user.take().and_then(|user| user.remember_token);
        if token.is_some_and(|token| !token.is_empty()) {
            // All the "remember me" cookies of this person stop working.
            self.new_remember_token(user)?;
        }
        self.session.clear()?;
        self.done(self.site, "You have been logged out.")
    }
}

/// Reads all the files of a folder. A request can only get one of these.
fn read_files(app: &mut App, folder: &Path, url: &str) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let (path, url) = (
            entry.path(),
            format!("{url}/{}", entry.file_name().to_string_lossy()),
        );
        if path.is_dir() {
            read_files(app, &path, &url)?;
            continue;
        }
        let kind = match path.extension().and_then(|kind| kind.to_str()) {
            Some("css") => "text/css; charset=UTF-8",
            Some("ico") => "image/vnd.microsoft.icon",
            Some("jpeg" | "jpg") => "image/jpeg",
            Some("js") => "text/javascript; charset=UTF-8",
            Some("json") => "application/json",
            Some("png") => "image/png",
            Some("svg") => "image/svg+xml",
            Some("txt") => "text/plain; charset=UTF-8",
            Some("webmanifest") => "application/manifest+json",
            _ => "application/octet-stream",
        };
        // The files stay in memory until the program ends.
        app.files.insert(url, (kind, fs::read(path)?.leak()));
    }
    Ok(())
}

fn main() -> Result<(), Error> {
    let setting = |name: &str, default: &str| env::var(name).unwrap_or_else(|_| default.into());
    let cost = setting("BCRYPT_ROUNDS", "12");
    let cost = cost.parse().ok().filter(|cost| (4..=31).contains(cost));
    let mut app = App {
        db: Pool::open(&setting("DATABASE_PATH", "database.sqlite"))?,
        pages: Pages::new(),
        files: HashMap::new(),
        bcrypt_cost: cost.ok_or_else(|| Error::Server("BCRYPT_ROUNDS is 4 to 31".into()))?,
    };
    if env::args().nth(1).as_deref() == Some("chirps:delete-all") {
        let count = app.db.get().execute("delete from chirps", [])?;
        println!("Successfully deleted {count} chirps.");
        return Ok(());
    }
    read_files(&mut app, Path::new(&setting("STATIC_PATH", "static")), "")?;
    let address = setting("BIND_ADDR", "127.0.0.1:8080");
    let listener = TcpListener::bind(&address)?;
    println!("http://{address}");
    let app = std::sync::Arc::new(app);
    let other = app.clone();
    http::serve(
        &listener,
        move |request| app.answer(request),
        move |status| other.refuse(status),
    )
}
