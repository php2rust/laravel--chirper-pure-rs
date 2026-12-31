//! Text: HTML, URLs, JSON and dates.

use std::fmt::Write;
use std::time::{SystemTime, UNIX_EPOCH};

/// `htmlspecialchars()` with `ENT_QUOTES`, as Blade writes a value.
pub fn escape(text: &str, out: &mut String) {
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        let entity = match byte {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#039;",
            _ => continue,
        };
        out.push_str(&text[start..at]);
        out.push_str(entity);
        start = at + 1;
    }
    out.push_str(&text[start..]);
}

/// PHP's `urlencode()`.
pub fn url_encode(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte.into()),
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX[usize::from(byte >> 4)].into());
                out.push(HEX[usize::from(byte & 15)].into());
            }
        }
    }
}

/// Replaces `%41` with `A`, and in a form also `+` with a space.
pub fn url_decode(text: &[u8], form: bool) -> String {
    let hex = |at: usize| (*text.get(at)? as char).to_digit(16);
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let mut byte = text[at];
        if byte == b'+' && form {
            byte = b' ';
        } else if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            byte = (high * 16 + low) as u8;
            at += 2;
        }
        out.push(byte);
        at += 1;
    }
    // Bytes that are not correct UTF-8 become U+FFFD, as Blade shows them.
    String::from_utf8(out).unwrap_or_else(|bad| String::from_utf8_lossy(bad.as_bytes()).into())
}

/// A text as `json_encode()` writes it, with `JSON_UNESCAPED_SLASHES` if `slashes` is false.
pub fn json_string(text: &str, slashes: bool, out: &mut String) {
    out.push('"');
    for unit in text.encode_utf16() {
        match unit {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x2f if slashes => out.push_str("\\/"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            0x0a => out.push_str("\\n"),
            0x0d => out.push_str("\\r"),
            0x09 => out.push_str("\\t"),
            0x20..=0x7f => out.push(unit as u8 as char),
            _ => _ = write!(out, "\\u{unit:04x}"),
        }
    }
    out.push('"');
}

/// Seconds from 1970, now.
pub fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs() as i64)
}

/// Year, month, day, hour, minute and second in UTC.
type Date = [i64; 6];

/// The algorithm "civil from days" of Howard Hinnant.
fn date(time: i64) -> Date {
    let days = time.div_euclid(86_400) + 719_468;
    let second = time.rem_euclid(86_400);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + days.div_euclid(146_097) * 400 + i64::from(month <= 2);
    [
        year,
        month,
        day,
        second / 3_600,
        second / 60 % 60,
        second % 60,
    ]
}

fn seconds([year, month, day, hour, minute, second]: Date) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    ((era * 146_097 + day_of_era - 719_468) * 24 + hour) * 3_600 + minute * 60 + second
}

/// `2026-12-30 11:09:00`, as Laravel stores a date.
pub fn sql_date(time: i64) -> String {
    let [y, m, d, h, i, s] = date(time);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{i:02}:{s:02}")
}

/// Reads a date that Laravel stored.
pub fn read_sql_date(text: &str) -> Option<i64> {
    let mut parts = text.split(['-', ' ', ':']).map(|part| part.parse().ok());
    let mut date = [0; 6];
    for value in &mut date {
        *value = parts.next()??;
    }
    parts.next().is_none().then(|| seconds(date))
}

/// `Wed, 30 Dec 2026 11:09:00 GMT`, for headers and cookies.
pub fn http_date(time: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let [y, m, d, h, i, s] = date(time);
    let day = DAYS[time.div_euclid(86_400).rem_euclid(7) as usize];
    let month = MONTHS[m as usize - 1];
    format!("{day}, {d:02} {month} {y} {h:02}:{i:02}:{s:02} GMT")
}

/// Carbon's `diffForHumans()`.
pub fn ago(then: i64, now: i64, out: &mut String) {
    // Carbon also counts the parts of a second, so the current second is over for a future date.
    let (from, to, side) = if then > now {
        (now + 1, then, "from now")
    } else {
        (then, now, "ago")
    };
    // The full months: one month after January 31 is "February 31", which is in March.
    let [year, month, day, hour, minute, second] = date(from);
    let after = |months: i64| {
        let (year, month) = (
            year + (month - 1 + months) / 12,
            (month - 1 + months) % 12 + 1,
        );
        seconds([year, month, day, hour, minute, second])
    };
    let last = date(to);
    let mut months = (last[0] - year) * 12 + last[1] - month;
    while after(months) > to {
        months -= 1;
    }
    let rest = to - after(months);
    let units = [
        (months / 12, "year"),
        (months, "month"),
        (rest / 604_800, "week"),
        (rest / 86_400, "day"),
        (rest / 3_600, "hour"),
        (rest / 60, "minute"),
    ];
    let first = units.into_iter().find(|(count, _)| *count > 0);
    let (count, unit) = first.unwrap_or((rest, "second"));
    let plural = if count == 1 { "" } else { "s" };
    _ = write!(out, "{count} {unit}{plural} {side}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for time in (-60_000_000_000..200_000_000_000).step_by(98_765_432) {
            assert_eq!(read_sql_date(&sql_date(time)), Some(time));
        }
        assert_eq!(sql_date(1_798_628_940), "2026-12-30 11:09:00");
        assert_eq!(http_date(1_798_628_940), "Wed, 30 Dec 2026 11:09:00 GMT");
        assert_eq!(read_sql_date("2026-12-30"), None);
    }

    #[test]
    fn ages_read_as_in_carbon() {
        const DAY: i64 = 86_400;
        // 2026-03-01 00:00:00. The month before it has 28 days.
        let now = 1_772_323_200;
        for (age, text) in [
            (0, "0 seconds ago"),
            (1, "1 second ago"),
            (60, "1 minute ago"),
            (7_200, "2 hours ago"),
            (6 * DAY, "6 days ago"),
            (13 * DAY, "1 week ago"),
            (28 * DAY, "1 month ago"),
            (29 * DAY + 86_399, "4 weeks ago"),
            (365 * DAY, "1 year ago"),
            (-121, "2 minutes from now"),
        ] {
            let mut out = String::new();
            ago(now - age, now, &mut out);
            assert_eq!(out, text);
        }
    }

    #[test]
    fn text_becomes_safe() {
        let mut out = String::new();
        escape("<a href=\"x\">'é' & b</a>", &mut out);
        assert_eq!(
            out,
            "&lt;a href=&quot;x&quot;&gt;&#039;é&#039; &amp; b&lt;/a&gt;"
        );
        out.clear();
        url_encode("a b+é~@x.y", &mut out);
        assert_eq!(out, "a+b%2B%C3%A9%7E%40x.y");
        assert_eq!(url_decode(out.as_bytes(), true), "a b+é~@x.y");
        assert_eq!(url_decode(b"%zz%4", true), "%zz%4");
        out.clear();
        json_string("é/\"\u{1f600}\n", false, &mut out);
        assert_eq!(out, r#""\u00e9/\"\ud83d\ude00\n""#);
    }
}
