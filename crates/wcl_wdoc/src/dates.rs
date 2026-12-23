//! The `format_date` builtin: an ISO 8601 date as text.

use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset};
use wcl_lang::{Environment, from_fn};

/// Install the `format_date(date, pattern)` builtin into a wdoc environment.
pub(crate) fn register(env: &mut Environment) {
    env.add_builtin(
        "format_date",
        from_fn(|date: String, pattern: String| format_date(&date, &pattern))
            .doc(
                "An ISO 8601 date written another way: `format_date(\"2026-01-05\", \"%e %B %Y\")` \
                 is `5 January 2026`. The date may have a time (`2026-01-05T09:30`, with or without \
                 seconds) and an offset (`Z`, `+01:00`). The names are in English.",
            )
            .param("date", "utf8", "The date, such as `2026-01-05`.")
            .param(
                "pattern",
                "utf8",
                "Text with codes in it: `%Y` year, `%y` its last two digits, `%m` month, `%B` its \
                 name, `%b` the short name, `%d` day, `%e` day without a zero, `%j` day of the \
                 year, `%A` weekday, `%a` its short name, `%H` hour, `%M` minute, `%S` second, \
                 `%z` offset, `%%` a percent sign.",
            )
            .returns("utf8", "The text."),
    );
}

/// `date` written after `pattern`.
fn format_date(date: &str, pattern: &str) -> Result<String, String> {
    let (at, offset) = parse(date).ok_or_else(|| {
        format!("`{date}` is not a date; write one as `2026-01-05` or `2026-01-05T09:30:00Z`")
    })?;
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let code = chars.next();
        let month = at.month().to_string();
        let weekday = at.weekday().to_string();
        out.push_str(&match code {
            Some('Y') => format!("{:04}", at.year()),
            Some('y') => format!("{:02}", at.year().rem_euclid(100)),
            Some('m') => format!("{:02}", u8::from(at.month())),
            Some('B') => month,
            Some('b') => month[..3].to_string(),
            Some('d') => format!("{:02}", at.day()),
            Some('e') => at.day().to_string(),
            Some('j') => format!("{:03}", at.ordinal()),
            Some('A') => weekday,
            Some('a') => weekday[..3].to_string(),
            Some('H') => format!("{:02}", at.hour()),
            Some('M') => format!("{:02}", at.minute()),
            Some('S') => format!("{:02}", at.second()),
            Some('z') => {
                let (hours, minutes, _) = offset.as_hms();
                let sign = if offset.is_negative() { '-' } else { '+' };
                format!("{sign}{:02}{:02}", hours.abs(), minutes.abs())
            }
            Some('%') => "%".to_string(),
            Some(other) => return Err(format!("`%{other}` is not a date code")),
            None => return Err("a date pattern may not end in `%`; write `%%`".to_string()),
        });
    }
    Ok(out)
}

/// The date and time in `text`, and its offset from UTC.
fn parse(text: &str) -> Option<(PrimitiveDateTime, UtcOffset)> {
    let text = text.trim();
    let (day, rest) = match text.split_once(['T', ' ']) {
        Some((day, rest)) => (day, Some(rest)),
        None => (text, None),
    };
    let mut parts = day.split('-');
    let mut part = || parts.next();
    let year = part()?.parse().ok()?;
    let month: u8 = part()?.parse().ok()?;
    let date = part()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let date = Date::from_calendar_date(year, Month::try_from(month).ok()?, date).ok()?;
    let Some(rest) = rest else {
        return Some((date.midnight(), UtcOffset::UTC));
    };
    let (clock, offset) = match rest.find(['Z', '+', '-']) {
        Some(at) => (&rest[..at], parse_offset(&rest[at..])?),
        None => (rest, UtcOffset::UTC),
    };
    let mut parts = clock.trim().split(':');
    let hour = parts.next()?.parse().ok()?;
    let minute = parts.next()?.parse().ok()?;
    let second = match parts.next() {
        // A fraction of a second is legal; no code writes it.
        Some(s) => s.split('.').next()?.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let time = Time::from_hms(hour, minute, second).ok()?;
    Some((date.with_time(time), offset))
}

/// `Z`, `+01:00`, `+0100` or `+01`.
fn parse_offset(text: &str) -> Option<UtcOffset> {
    if text == "Z" {
        return Some(UtcOffset::UTC);
    }
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits = text[1..].replace(':', "");
    if !digits.bytes().all(|b| b.is_ascii_digit()) || !matches!(digits.len(), 2 | 4) {
        return None;
    }
    let hours: i8 = digits[..2].parse().ok()?;
    let minutes: i8 = digits
        .get(2..)
        .filter(|m| !m.is_empty())
        .map_or(Some(0), |m| m.parse().ok())?;
    UtcOffset::from_hms(sign * hours, sign * minutes, 0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_written_after_a_pattern() {
        let rfc822 = "%a, %d %b %Y %H:%M:%S %z";
        for (date, pattern, want) in [
            ("2026-01-05", "%e %B %Y", "5 January 2026"),
            ("2026-01-05", rfc822, "Mon, 05 Jan 2026 00:00:00 +0000"),
            (
                "2026-01-05T09:30:05Z",
                rfc822,
                "Mon, 05 Jan 2026 09:30:05 +0000",
            ),
            ("2026-01-05 09:30-03:30", "%H.%M %z", "09.30 -0330"),
            ("2026-01-05T09:30:05.25+01", "%S %z %%", "05 +0100 %"),
            ("2024-12-31", "%A %j %y/%m", "Tuesday 366 24/12"),
        ] {
            assert_eq!(format_date(date, pattern).as_deref(), Ok(want));
        }
    }

    #[test]
    fn a_bad_date_or_pattern_is_an_error() {
        for date in [
            "",
            "2026",
            "2026-13-01",
            "2026-02-30",
            "soon",
            "2026-01-05T25:00",
            "2026-01-05T09:30+é1",
        ] {
            assert!(format_date(date, "%Y").is_err(), "{date}");
        }
        assert!(format_date("2026-01-05", "%Q").is_err());
        assert!(format_date("2026-01-05", "100%").is_err());
    }
}
