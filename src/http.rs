//! HTTP/1.1 on `std::net`: one thread for each connection.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::text::{http_date, now};

/// More connections wait until one ends.
const MAX_CONNECTIONS: usize = 1_024;
const MAX_HEAD: usize = 64 * 1_024;
/// The default `post_max_size` of PHP.
const MAX_BODY: usize = 8 * 1_024 * 1_024;
/// How long a connection can do nothing between two requests.
const IDLE: Duration = Duration::from_secs(60);
/// How long a visitor can take for the head of a request, and then for its body.
const RECEIVE: Duration = Duration::from_secs(15);
const SEND: Duration = Duration::from_secs(30);

/// A request.
pub struct Request {
    /// As sent, such as `POST`.
    pub method: String,
    /// The path and the query, as sent.
    pub target: String,
    /// The names have small letters.
    headers: Vec<(String, String)>,
    /// The form or JSON.
    pub body: Vec<u8>,
    /// The visitor.
    pub address: IpAddr,
}

impl Request {
    /// The value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|header| header.0 == name)?;
        Some(&found.1)
    }

    /// The value of a cookie.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        let cookies = self.header("cookie")?.split(';');
        let mut pairs = cookies.filter_map(|cookie| cookie.trim().split_once('='));
        Some(pairs.find(|pair| pair.0 == name)?.1)
    }
}

/// The content of an answer.
pub enum Body {
    /// Made for this answer.
    Page(String),
    /// A file, which stays in memory.
    File(&'static [u8]),
}

/// An answer.
pub struct Response {
    /// Such as 200.
    pub status: u16,
    /// Without the ones about the connection.
    pub headers: Vec<(&'static str, String)>,
    /// Not sent for `HEAD`.
    pub body: Body,
}

/// The text of a status.
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        419 => "Page Expired",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        _ => "Server Error",
    }
}

/// What a request that cannot be read gets.
enum Failure {
    /// The visitor went away, or was too slow.
    Gone,
    Status(u16),
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Gone
    }
}

struct Connection {
    stream: TcpStream,
    address: IpAddr,
    /// Received, but not used.
    buffer: Vec<u8>,
}

impl Connection {
    fn receive(&mut self, until: Instant) -> Result<(), Failure> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::Gone);
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut part = [0; 8 * 1_024];
        let count = loop {
            match self.stream.read(&mut part) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        if count == 0 {
            return Err(Failure::Gone);
        }
        self.buffer.extend_from_slice(&part[..count]);
        Ok(())
    }

    /// Takes the text up to `end`, which is not longer than `limit`.
    fn take_until(&mut self, end: &[u8], limit: usize, until: Instant) -> Result<String, Failure> {
        let mut searched = 0;
        loop {
            let mut windows = self.buffer[searched..].windows(end.len());
            let found = windows.position(|window| window == end);
            if searched + found.unwrap_or(0) > limit
                || (found.is_none() && self.buffer.len() > limit)
            {
                return Err(Failure::Status(431));
            }
            if let Some(found) = found {
                let rest = self.buffer.split_off(searched + found + end.len());
                let mut text = std::mem::replace(&mut self.buffer, rest);
                text.truncate(searched + found);
                return String::from_utf8(text).or_else(|bad| {
                    Ok(bad.into_bytes().iter().map(|byte| *byte as char).collect())
                });
            }
            searched = (self.buffer.len() + 1).saturating_sub(end.len());
            self.receive(until)?;
        }
    }

    fn take(&mut self, length: usize, until: Instant) -> Result<Vec<u8>, Failure> {
        while self.buffer.len() < length {
            self.receive(until)?;
        }
        let rest = self.buffer.split_off(length);
        Ok(std::mem::replace(&mut self.buffer, rest))
    }

    /// Reads a request. The second value tells if the connection stays open.
    fn request(&mut self) -> Result<(Request, bool), Failure> {
        let wrong = || Failure::Status(400);
        if self.buffer.is_empty() {
            self.receive(Instant::now() + IDLE)?;
        }
        let head = self.take_until(b"\r\n\r\n", MAX_HEAD, Instant::now() + RECEIVE)?;
        // A program can send an empty line before a request.
        let mut lines = head.trim_start_matches("\r\n").split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (Some(method), Some(target), Some(version), None) =
            (first.next(), first.next(), first.next(), first.next())
        else {
            return Err(wrong());
        };
        let is_new = version == "HTTP/1.1";
        if !(is_new || version == "HTTP/1.0") || method.is_empty() || !target.starts_with('/') {
            return Err(wrong());
        }
        let mut request = Request {
            method: method.into(),
            target: target.into(),
            headers: Vec::with_capacity(16),
            body: Vec::new(),
            address: self.address,
        };
        for line in lines {
            let (name, value) = line.split_once(':').ok_or_else(wrong)?;
            let is_token =
                |byte: u8| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte);
            if name.is_empty() || !name.bytes().all(is_token) || value.contains(['\r', '\n', '\0'])
            {
                return Err(wrong());
            }
            let name = name.to_ascii_lowercase();
            // Two different lengths are a known way to hide a request in another one.
            let only_one = ["content-length", "transfer-encoding", "host"];
            if only_one.contains(&&*name) && request.header(&name).is_some() {
                return Err(wrong());
            }
            request.headers.push((name, value.trim().into()));
        }
        let connection = request
            .header("connection")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let has = |word: &str| connection.split(',').any(|part| part.trim() == word);
        let stays = if is_new {
            !has("close")
        } else {
            has("keep-alive")
        };
        if request
            .header("expect")
            .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"))
        {
            self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let until = Instant::now() + RECEIVE;
        match (
            request.header("transfer-encoding"),
            request.header("content-length"),
        ) {
            (None, None) => {}
            (None, Some(length)) => {
                let is_number =
                    !length.is_empty() && length.bytes().all(|byte| byte.is_ascii_digit());
                let length = length
                    .parse()
                    .ok()
                    .filter(|_| is_number)
                    .ok_or_else(wrong)?;
                if length > MAX_BODY {
                    return Err(Failure::Status(413));
                }
                request.body = self.take(length, until)?;
            }
            (Some(coding), None) if coding.eq_ignore_ascii_case("chunked") => loop {
                let size = self.take_until(b"\r\n", 1_024, until)?;
                let size = size.split(';').next().unwrap_or_default().trim();
                if size.is_empty() || !size.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(wrong());
                }
                let size = usize::from_str_radix(size, 16).map_err(|_| wrong())?;
                if size.saturating_add(request.body.len()) > MAX_BODY {
                    return Err(Failure::Status(413));
                }
                if size == 0 {
                    // Headers can follow. Nothing here uses them.
                    while !self.take_until(b"\r\n", MAX_HEAD, until)?.is_empty() {}
                    break;
                }
                request.body.append(&mut self.take(size, until)?);
                if self.take(2, until)? != b"\r\n" {
                    return Err(wrong());
                }
            },
            (Some(_), None) => return Err(Failure::Status(501)),
            (Some(_), Some(_)) => return Err(wrong()),
        }
        Ok((request, stays))
    }

    fn send(&mut self, response: &Response, is_head: bool, stays: bool) -> io::Result<()> {
        let body = match &response.body {
            Body::Page(page) => page.as_bytes(),
            Body::File(file) => file,
        };
        let status = response.status;
        let mut out = Vec::with_capacity(1_024 + if is_head { 0 } else { body.len() });
        write!(
            out,
            "HTTP/1.1 {status} {}\r\nDate: {}\r\n",
            reason(status),
            http_date(now())
        )?;
        for (name, value) in &response.headers {
            // No value can start a new line.
            let value = value.replace(|c: char| c.is_ascii_control(), "");
            write!(out, "{name}: {value}\r\n")?;
        }
        let connection = if stays { "keep-alive" } else { "close" };
        write!(
            out,
            "Content-Length: {}\r\nConnection: {connection}\r\n\r\n",
            body.len()
        )?;
        if !is_head {
            out.extend_from_slice(body);
        }
        self.stream.write_all(&out)
    }

    fn serve(
        &mut self,
        answer: &impl Fn(&Request) -> Response,
        refuse: &impl Fn(u16) -> Response,
    ) -> io::Result<()> {
        self.stream.set_nodelay(true)?;
        self.stream.set_write_timeout(Some(SEND))?;
        loop {
            match self.request() {
                Ok((request, stays)) => {
                    self.send(&answer(&request), request.method == "HEAD", stays)?;
                    if !stays {
                        return Ok(());
                    }
                }
                Err(Failure::Gone) => return Ok(()),
                Err(Failure::Status(status)) => {
                    self.send(&refuse(status), false, false)?;
                    // Without this, the visitor can lose the answer while it still sends.
                    self.stream.shutdown(std::net::Shutdown::Write)?;
                    let until = Instant::now() + Duration::from_secs(1);
                    while self.receive(until).is_ok() {
                        self.buffer.clear();
                    }
                    return Ok(());
                }
            }
        }
    }
}

/// Answers all requests, and does not return.
///
/// `refuse` gives the answer for a request that is not correct.
pub fn serve(
    listener: &TcpListener,
    answer: impl Fn(&Request) -> Response + Send + Sync + 'static,
    refuse: impl Fn(u16) -> Response + Send + Sync + 'static,
) -> ! {
    let open = Arc::new((Mutex::new(0), Condvar::new()));
    let answer = Arc::new((answer, refuse));
    loop {
        let (stream, address) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(error) => {
                // Such as too many open files: wait, and do not fill the log.
                eprintln!("no new connection: {error}");
                thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let (count, ended) = &*open;
        let lock = count.lock().unwrap_or_else(PoisonError::into_inner);
        let full = |count: &mut usize| *count >= MAX_CONNECTIONS;
        *ended
            .wait_while(lock, full)
            .unwrap_or_else(PoisonError::into_inner) += 1;
        let (answer, place) = (Arc::clone(&answer), Place(Arc::clone(&open)));
        // If the system has no thread, `place` ends here and the connection closes.
        let started = thread::Builder::new()
            .stack_size(512 * 1_024)
            .spawn(move || {
                let _place = place;
                let mut connection = Connection {
                    stream,
                    address: address.ip().to_canonical(),
                    buffer: Vec::new(),
                };
                _ = connection.serve(&answer.0, &answer.1);
            });
        if let Err(error) = started {
            eprintln!("no new thread: {error}");
        }
    }
}

/// One of the `MAX_CONNECTIONS`. It becomes free also when a thread panics.
struct Place(Arc<(Mutex<usize>, Condvar)>);

impl Drop for Place {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.1.notify_one();
    }
}
