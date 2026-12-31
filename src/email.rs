//! Laravel's rule `email`: the grammar of RFC 5322, as the package `egulias/email-validator` reads
//! it (its `RFCValidation`). The steps are in the order of that package, also where it is strange.

use crate::unicode::NOT_IN_ADDRESS;

/// What a token is: its own letter for most signs, or one of these names.
type Kind = u8;
const END: Kind = 255;
const WORD: Kind = b'a';
const LINE_END: Kind = b'n';
/// A token that can be anywhere in the local part only.
const OTHER: Kind = b'o';

struct Address<'a> {
    tokens: Vec<(Kind, &'a str)>,
    at: usize,
}

/// Whether this is a correct e-mail address.
pub fn is_email(text: &str) -> bool {
    let Some(tokens) = tokens(text) else {
        return false;
    };
    let mut address = Address { tokens, at: 0 };
    address.kind(0) != b'@' && address.local().is_some() && address.domain().is_some()
}

/// Cuts the text into tokens. Nothing: a character that no address can have.
fn tokens(text: &str) -> Option<Vec<(Kind, &str)>> {
    // The two characters are the same as `s` and `k` when case does not count.
    let is_letter = |c: char| c.is_ascii_alphabetic() || c == '\u{17f}' || c == '\u{212a}';
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let run = |test: &dyn Fn(char) -> bool| rest.find(|c| !test(c)).unwrap_or(rest.len());
        let (kind, length) = if is_letter(first) {
            let letters = run(&is_letter);
            let length = letters + usize::from(rest[letters..].starts_with(['4', '6']));
            let tag = &rest[..length] == "IPv6";
            (if tag { OTHER } else { WORD }, length)
        } else if first.is_ascii_digit() {
            (WORD, run(&|c| c.is_ascii_digit()))
        } else if rest.starts_with("\r\n") {
            (LINE_END, 2)
        } else if ["::", "¿", "¡"].iter().any(|sign| rest.starts_with(sign)) {
            (OTHER, 2)
        } else if first.is_ascii() {
            let known = !first.is_ascii_control() || matches!(first, '\0' | '\t' | '\n' | '\r');
            (known.then_some(first as Kind)?, 1)
        } else {
            let code = u32::from(first);
            let group = NOT_IN_ADDRESS.partition_point(|(_, last)| *last < code);
            if NOT_IN_ADDRESS
                .get(group)
                .is_some_and(|(start, _)| *start <= code)
            {
                return None;
            }
            (WORD, first.len_utf8())
        };
        tokens.push((kind, &rest[..length]));
        rest = &rest[length..];
    }
    Some(tokens)
}

/// `Some` if the condition is not true: the address has no mistake here.
fn never(mistake: bool) -> Option<()> {
    (!mistake).then_some(())
}

impl Address<'_> {
    fn kind(&self, at: usize) -> Kind {
        self.tokens.get(at).map_or(END, |token| token.0)
    }

    fn now(&self) -> Kind {
        self.kind(self.at)
    }

    fn next(&self) -> Kind {
        self.kind(self.at + 1)
    }

    fn previous(&self) -> Kind {
        self.at.checked_sub(1).map_or(END, |at| self.kind(at))
    }

    /// Whether this sign comes later.
    fn has(&self, kind: Kind) -> bool {
        self.tokens
            .iter()
            .skip(self.at + 1)
            .any(|token| token.0 == kind)
    }

    /// Goes to the next token. False if that one is the last.
    fn step(&mut self) -> bool {
        self.at += 1;
        self.next() != END
    }

    fn is_escaped(&self) -> bool {
        self.previous() == b'\\' && self.now() != WORD
    }

    /// The end of a line must have a space after it.
    fn line_end(&self) -> Option<()> {
        never(self.now() == LINE_END && !matches!(self.next(), b' ' | b'\t'))
    }

    /// The part before the `@`.
    fn local(&mut self) -> Option<()> {
        // The last token that is not a space.
        let mut last = END;
        while !matches!(self.now(), b'@' | END) {
            never(self.now() == b'.' && last == END)?;
            if self.now() == b'"' {
                self.quoted()?;
            }
            if matches!(self.now(), b'(' | b')') {
                self.comment(true)?;
            }
            let (now, next) = (self.now(), self.next());
            never(now == b'.' && (matches!(next, b'.' | b'@') || last == b'.'))?;
            never(now == b'\\' && next == WORD)?;
            never(matches!(
                now,
                b',' | b']' | b'[' | b'>' | b'<' | b':' | b';'
            ))?;
            let is_space = matches!(now, b' ' | b'\t' | b'\r' | b'\n' | LINE_END);
            if !is_space || self.is_escaped() {
                last = now;
            } else {
                self.line_end()?;
                let word_can_follow = matches!(last, END | b'.' | b'@') || self.previous() == b'@';
                never(now == b'\r' || now == b'\n' || (next == WORD && !word_can_follow))?;
            }
            self.step();
        }
        never(self.now() == b'@' && last == b'.')
    }

    /// `"…"`, up to its end.
    fn quoted(&mut self) -> Option<()> {
        self.quote()?;
        self.step();
        while !matches!(self.now(), b'"' | END) {
            self.line_end()?;
            if self.now() == b'\\' && self.next() == b'"' {
                self.step();
            }
            self.step();
            let control = matches!(self.now(), 0 | b'\t' | b'\r' | b'\n');
            never(control && !self.is_escaped())?;
        }
        if self.previous() == b'\\' {
            return self.quote();
        }
        never(self.next() != b'@')
    }

    fn quote(&self) -> Option<()> {
        never(self.next() == WORD && self.previous() == WORD)?;
        never(!self.has(b'"'))
    }

    /// `(…)`, up to the token before the `@`, or in the domain before a `.` or `[`.
    fn comment(&mut self, in_local: bool) -> Option<()> {
        never(self.now() == b')' || !self.has(b')'))?;
        let mut open = 1;
        let mut has_more = true;
        let mut has_text = false;
        while has_more {
            if in_local {
                if self.next() == b'@' {
                    break;
                }
            } else {
                has_text |= open == 0 && self.now() != b')';
                if open == 0 && matches!(self.next(), b'.' | b'[') {
                    break;
                }
            }
            never(matches!(self.now(), b'\r' | b'\n'))?;
            self.line_end()?;
            match self.next() {
                b'(' => open += 1,
                b')' => open -= 1,
                _ => {}
            }
            has_more = self.step();
        }
        never(open != 0)?;
        match self.next() {
            b'@' => never(!in_local),
            b'.' => never(in_local),
            b'[' => never(in_local || has_text),
            _ => None,
        }
    }

    /// The part after the `@`.
    fn domain(&mut self) -> Option<()> {
        let bytes: usize = self
            .tokens
            .iter()
            .skip(self.at + 1)
            .map(|token| token.1.len())
            .sum();
        never(bytes > 253)?;
        self.step();
        never(matches!(self.now(), b'.' | b'-' | b'@' | END))?;
        let mut label = String::new();
        let mut has_comments = false;
        let mut can_be_literal = true;
        while self.now() != END {
            let mut is_comment = false;
            if matches!(self.now(), b'(' | b')') {
                has_comments = true;
                self.comment(false)?;
                is_comment = self.now() == b')';
            }
            let (now, next) = (self.now(), self.next());
            if now == b'[' {
                never(!can_be_literal || !self.has(b']'))?;
                return self.literal();
            }
            can_be_literal &= is_comment;
            match now {
                b'.' => {
                    never(next == b'.' || is_too_long(&label))?;
                    label.clear();
                }
                b'-' => never(next == b'.')?,
                WORD => {}
                b'(' | b')' => never(!has_comments)?,
                _ => return None,
            }
            if now != b'.' {
                label.push_str(self.tokens[self.at].1);
            }
            self.step();
        }
        never(is_too_long(&label) || matches!(self.previous(), b'.' | b'-'))
    }

    /// `[…]`, with an IP address or other text, at the end.
    fn literal(&mut self) -> Option<()> {
        loop {
            never(matches!(self.now(), 0 | b'\\'))?;
            self.line_end()?;
            never(matches!(self.next(), b'[' | b'\r'))?;
            if self.now() == b']' || !self.step() {
                break;
            }
        }
        self.step();
        never(self.now() != END || self.previous() == b'-')
    }
}

/// A part of a domain has 63 letters at most, in the form that DNS uses.
fn is_too_long(label: &str) -> bool {
    label.len() > 63 && (label.is_ascii() || label.len() > 253)
        || !label.is_ascii() && "xn--".len() + punycode_length(&label.to_lowercase()) > 63
}

/// How many letters the text has in Punycode (RFC 3492).
fn punycode_length(label: &str) -> usize {
    let points: Vec<u32> = label.chars().map(u32::from).collect();
    let basic = points.iter().filter(|point| **point < 128).count();
    let mut length = basic + usize::from(basic > 0);
    let (mut done, mut code, mut delta, mut bias) = (basic, 128, 0_u64, 72);
    while let Some(next) = points.iter().filter(|point| **point >= code).min() {
        delta += u64::from(next - code) * (done as u64 + 1);
        code = *next;
        for point in &points {
            delta += u64::from(*point < code);
            if *point == code {
                let mut rest = delta;
                for base in (36..).step_by(36) {
                    let limit = u64::clamp(base.max(bias) - bias, 1, 26);
                    length += 1;
                    if rest < limit {
                        break;
                    }
                    rest = (rest - limit) / (36 - limit);
                }
                delta /= if done == basic { 700 } else { 2 };
                done += 1;
                delta += delta / done as u64;
                bias = 0;
                while delta > 455 {
                    delta /= 35;
                    bias += 36;
                }
                bias += 36 * delta / (delta + 38);
                delta = 0;
            }
        }
        delta += 1;
        code += 1;
    }
    length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_as_in_laravel() {
        for good in [
            "a@b",
            "ann@example.com",
            "\"q q\"@example.com",
            "ü@example.com",
            "a@exämple.com",
            "a@[127.0.0.1]",
            "o'neil@example",
            "a(note)@example.com",
        ] {
            assert!(is_email(good), "{good}");
        }
        for bad in [
            "",
            "plain",
            "a b@example.com",
            "a@example.com.",
            ".a@example.com",
            "a..b@example.com",
            "a@-x.com",
            "<x>@example.com",
            "a@b@c.com",
            "a@example.com\nx",
            "a@",
            "@b",
            "€@x.com",
        ] {
            assert!(!is_email(bad), "{bad}");
        }
    }

    #[test]
    fn punycode_has_the_right_length() {
        for (text, code) in [("bücher", "bcher-kva"), ("例え", "r8jz45g"), ("ü", "tda")] {
            assert_eq!(punycode_length(text), code.len(), "{text}");
        }
    }
}
