//! The fields of a request, as Laravel's `$request->input()` gives them.

use crate::http::Request;
use crate::text::url_decode;

/// The value of a field.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Not sent, or empty.
    Null,
    /// A text.
    Text(String),
    /// A number or a boolean in JSON, as text.
    Scalar(String),
    /// A field such as `name[]`, with this many parts.
    Array(usize),
}

impl Value {
    /// The text of a text, number or boolean.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) | Self::Scalar(text) => Some(text),
            Self::Null | Self::Array(_) => None,
        }
    }
}

/// All the fields.
pub struct Input(Vec<(String, Value)>);

impl Input {
    /// Reads the body, and then the query for the fields that the body does not have.
    pub fn read(request: &Request) -> Self {
        let mut input = Self(Vec::new());
        let content_type = request.header("content-type").unwrap_or_default();
        let kind = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if kind.contains("/json") || kind.contains("+json") {
            let body = String::from_utf8_lossy(&request.body);
            input.0 = Json { text: &body, at: 0 }.document().unwrap_or_default();
        } else if kind == "application/x-www-form-urlencoded" {
            input.form(&request.body);
        } else if kind == "multipart/form-data" && request.method == "POST" {
            input.multipart(&request.body, content_type);
        }
        let query = request.target.split_once('?').unwrap_or_default().1;
        let mut from_query = Self(Vec::new());
        from_query.form(query.as_bytes());
        for (name, value) in from_query.0 {
            if !input.has(&name) {
                input.0.push((name, value));
            }
        }
        // The middleware `TrimStrings` and `ConvertEmptyStringsToNull`.
        for (name, value) in &mut input.0 {
            if let Value::Text(text) = value {
                if !matches!(
                    &**name,
                    "password" | "password_confirmation" | "current_password"
                ) {
                    *text = trim(text).into();
                }
                if text.is_empty() {
                    *value = Value::Null;
                }
            }
        }
        input
    }

    /// Whether the field was sent, also if it is empty.
    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|field| field.0 == name)
    }

    /// The value of a field.
    pub fn get(&self, name: &str) -> &Value {
        let field = self.0.iter().find(|field| field.0 == name);
        field.map_or(&Value::Null, |field| &field.1)
    }

    /// `$request->boolean($name)`.
    pub fn is_on(&self, name: &str) -> bool {
        let text = self
            .get(name)
            .text()
            .unwrap_or_default()
            .to_ascii_lowercase();
        matches!(&*text, "1" | "true" | "on" | "yes")
    }

    /// PHP's rules for names: `name[]` is an array, and the last value of a name is the one.
    fn set(&mut self, name: &str, text: String) {
        let name = name.trim_start_matches(' ');
        let (name, is_array) = match name.find('[') {
            Some(at) if at > 0 && name[at..].contains(']') => (&name[..at], true),
            _ => (name, false),
        };
        let name = name.replace([' ', '.', '['], "_");
        if name.is_empty() {
            return;
        }
        let old = self.0.iter_mut().find(|field| field.0 == name);
        let value = match &old {
            Some((_, Value::Array(count))) if is_array => Value::Array(count + 1),
            _ if is_array => Value::Array(1),
            _ => Value::Text(text),
        };
        match old {
            Some(field) => field.1 = value,
            None => self.0.push((name, value)),
        }
    }

    fn form(&mut self, body: &[u8]) {
        for pair in body
            .split(|byte| *byte == b'&')
            .filter(|pair| !pair.is_empty())
        {
            let at = pair
                .iter()
                .position(|byte| *byte == b'=')
                .unwrap_or(pair.len());
            let value = pair.get(at + 1..).unwrap_or_default();
            self.set(&url_decode(&pair[..at], true), url_decode(value, true));
        }
    }

    fn multipart(&mut self, body: &[u8], content_type: &str) {
        let body = String::from_utf8_lossy(body);
        let Some((_, mark)) = content_type.split_once("boundary=") else {
            return;
        };
        let mark = mark.split(';').next().unwrap_or_default().trim_matches('"');
        if mark.is_empty() {
            return;
        }
        for part in format!("\r\n{body}")
            .split(&format!("\r\n--{mark}"))
            .skip(1)
        {
            let Some((head, value)) = part.split_once("\r\n\r\n") else {
                continue;
            };
            let name = head
                .split_once(" name=\"")
                .and_then(|(_, rest)| rest.split_once('"'));
            // No page has a field for a file.
            if let (Some((name, _)), false) = (name, head.contains("filename=")) {
                self.set(name, value.into());
            }
        }
    }
}

/// Laravel's `Str::trim()`: spaces, and characters that nobody can see.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| {
        matches!(c, '\0' | '\t'..='\r' | ' ' | '\u{a0}' | '\u{ad}' | '\u{34f}' | '\u{61c}'
            | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180e}'
            | '\u{2000}'..='\u{200f}' | '\u{202f}' | '\u{205f}'..='\u{2065}'
            | '\u{206a}'..='\u{206f}' | '\u{2800}' | '\u{3000}' | '\u{3164}' | '\u{feff}'
            | '\u{ffa0}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0020}')
    })
}

/// A reader for a JSON object with fields.
struct Json<'a> {
    text: &'a str,
    at: usize,
}

impl Json<'_> {
    /// Nothing: it is not correct JSON, or not an object.
    fn document(mut self) -> Option<Vec<(String, Value)>> {
        let mut fields: Vec<(String, Value)> = Vec::new();
        self.items(b'{', b'}', 0, &mut |json, depth| {
            let name = json.key()?;
            let value = json.value(depth)?;
            fields.retain(|field| field.0 != name);
            fields.push((name, value));
            Some(())
        })?;
        self.peek().is_none().then_some(fields)
    }

    /// The next byte that is not a space.
    fn peek(&mut self) -> Option<u8> {
        let rest = &self.text.as_bytes()[self.at..];
        self.at += rest
            .iter()
            .take_while(|byte| b" \t\r\n".contains(byte))
            .count();
        self.text.as_bytes().get(self.at).copied()
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (self.peek()? == byte).then(|| self.at += 1)
    }

    /// Reads the parts of an array or object, and counts them.
    fn items(
        &mut self,
        start: u8,
        end: u8,
        depth: usize,
        read: &mut dyn FnMut(&mut Self, usize) -> Option<()>,
    ) -> Option<usize> {
        self.expect(start)?;
        if depth > 100 {
            return None;
        }
        if self.peek()? == end {
            self.at += 1;
            return Some(0);
        }
        for count in 1.. {
            read(self, depth + 1)?;
            if self.peek()? == end {
                self.at += 1;
                return Some(count);
            }
            self.expect(b',')?;
        }
        None
    }

    fn key(&mut self) -> Option<String> {
        let name = self.string()?;
        self.expect(b':')?;
        Some(name)
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        let mut skip = |json: &mut Self, depth| json.value(depth).map(|_| ());
        match self.peek()? {
            b'"' => self.string().map(Value::Text),
            b'[' => self.items(b'[', b']', depth, &mut skip).map(Value::Array),
            b'{' => self
                .items(b'{', b'}', depth, &mut |json, depth| {
                    json.key()?;
                    json.value(depth).map(|_| ())
                })
                .map(Value::Array),
            _ => {
                let rest = &self.text[self.at..];
                let end = rest.find([',', ']', '}', ' ', '\t', '\r', '\n']);
                let word = &rest[..end.unwrap_or(rest.len())];
                self.at += word.len();
                match word {
                    "null" => Some(Value::Null),
                    "true" => Some(Value::Scalar("1".into())),
                    "false" => Some(Value::Scalar(String::new())),
                    _ if word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) => {
                        word.parse::<f64>().ok()?;
                        Some(Value::Scalar(word.into()))
                    }
                    _ => None,
                }
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut units = Vec::new();
        loop {
            let c = self.text[self.at..].chars().next()?;
            self.at += c.len_utf8();
            match c {
                '"' => return String::from_utf16(&units).ok(),
                '\0'..='\u{1f}' => return None,
                '\\' => {
                    let sign = *self.text.as_bytes().get(self.at)?;
                    self.at += 1;
                    units.push(match sign {
                        b'"' | b'\\' | b'/' => sign.into(),
                        b'b' => 8,
                        b'f' => 12,
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'u' => {
                            let code = self.text.get(self.at..self.at + 4)?;
                            self.at += 4;
                            u16::from_str_radix(code, 16)
                                .ok()
                                .filter(|_| !code.starts_with('+'))?
                        }
                        _ => return None,
                    });
                }
                _ => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn forms_are_read_as_in_php() {
        let mut input = Input(Vec::new());
        input.form(b"a=1&b[]=x&b[]=y&a=2&c&d+e=%41+%42&f[=z");
        assert_eq!(input.get("a"), &text("2"));
        assert_eq!(input.get("b"), &Value::Array(2));
        assert_eq!(input.get("c"), &text(""));
        assert_eq!(input.get("d_e"), &text("A B"));
        assert_eq!(input.get("f_"), &text("z"));
        assert_eq!(input.get("none"), &Value::Null);
        let body = b"--X\r\nContent-Disposition: form-data; name=\"m\"\r\n\r\na\r\nb\r\n--X--\r\n";
        input.multipart(body, "multipart/form-data; boundary=X");
        assert_eq!(input.get("m"), &text("a\r\nb"));
    }

    #[test]
    fn json_is_read() {
        let read = |text| Json { text, at: 0 }.document();
        let fields =
            read(r#" {"a":"\u00e9\ud83d\ude00\n","b":[1,{"c":null}],"d":-1.5e3,"e":false} "#);
        let expected = [
            ("a", text("é😀\n")),
            ("b", Value::Array(2)),
            ("d", Value::Scalar("-1.5e3".into())),
            ("e", Value::Scalar(String::new())),
        ];
        assert_eq!(
            fields,
            Some(expected.map(|(name, value)| (name.into(), value)).into())
        );
        for bad in [
            "",
            "[1]",
            "{\"a\":1,}",
            "{\"a\":\"\\ud800\"}",
            "{\"a\":x}",
            "{} {}",
            "{\"a\"",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        assert_eq!(read(&"{\"a\":".repeat(100_000)), None);
    }
}
