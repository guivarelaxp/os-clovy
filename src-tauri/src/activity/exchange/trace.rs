//! Trace 0.2.1. The selected UTF-8 bytes are the only input. No path in a
//! record is opened. Drop contextual fields before doing any interval math.
use super::{invalid, Span};
use crate::activity::{filter, settings::ActivitySettings, store::StoreError};
use chrono::DateTime;
use std::collections::BTreeSet;

const HEADER: [&str; 9] = [
    "start",
    "end",
    "seconds",
    "app",
    "bundle_id",
    "title",
    "path",
    "url",
    "tags",
];
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub struct Parsed {
    pub rows: Vec<Record>,
    pub errors: usize,
    pub denied: usize,
    pub withheld: Vec<Span>,
    pub duplicates: usize,
}
pub struct Record {
    pub span: Span,
    pub app: String,
    pub bundle: String,
}

// A quote in a bare field or a missing closing quote makes the next
// record boundary unknowable. Reject the file instead of guessing.
fn records(
    csv: &str,
    mut accept: impl FnMut(&[String]) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    if csv.len() > MAX_BYTES || csv.contains('\0') {
        return Err(invalid());
    }
    let mut chars = csv.trim_start_matches('\u{feff}').chars().peekable();
    let mut fields = Vec::with_capacity(9);
    let mut count = 0;
    while chars.peek().is_some() {
        let mut field = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next().ok_or_else(invalid)? {
                    '"' if chars.peek() == Some(&'"') => {
                        chars.next();
                        field.push('"');
                    }
                    '"' => break,
                    c => field.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| !matches!(c, ',' | '\r' | '\n')) {
                if c == '"' {
                    return Err(invalid());
                }
                field.push(c);
            }
        }
        fields.push(field);
        if fields.len() > 64 {
            return Err(invalid());
        }
        match chars.next() {
            Some(',') => {
                if chars.peek().is_some() {
                    continue;
                }
                fields.push(String::new());
            }
            Some('\r') => {
                chars.next_if_eq(&'\n');
            }
            Some('\n') | None => {}
            _ => return Err(invalid()),
        }
        if count == 0 {
            if fields != HEADER {
                return Err(invalid());
            }
        } else if !(fields.len() == 1 && fields[0].is_empty()) {
            accept(&fields)?;
        }
        count += 1;
        if count > 100001 {
            return Err(invalid());
        }
        fields.clear();
    }
    if count == 0 {
        return Err(invalid());
    }
    Ok(())
}
fn interval(row: &[String]) -> Option<Span> {
    if row.len() != 9 {
        return None;
    }
    let parse = |date: &str| {
        if date.ends_with("-00:00") {
            return None;
        }
        DateTime::parse_from_rfc3339(date)
            .ok()
            .map(|d| d.timestamp_millis())
    };
    let a = parse(&row[0])?;
    let b = parse(&row[1])?;
    let seconds = row[2].parse::<f64>().ok()?;
    (b > a
        && seconds.is_finite()
        && seconds > 0.
        && ((b - a) as f64 - seconds * 1000.).abs() <= 1000.)
        .then_some((a, b))
}
fn allowed(row: &[String], settings: &ActivitySettings) -> bool {
    let app = row[3].trim();
    let bundle = row[4].trim();
    // The export has no independent private-tab flag. A URL or a browser
    // identity alone cannot establish that the window was public.
    !(app.is_empty()
        || app.len() > 256
        || app.chars().any(char::is_control)
        || bundle.is_empty()
        || bundle.len() > 256
        || !bundle.contains('.')
        || !bundle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        || matches!(
            row[5].trim().to_lowercase().as_str(),
            "" | "unknown"
                | "unavailable"
                | "n/a"
                | "null"
                | "redacted"
                | "[redacted]"
                | "[private]"
                | "indisponível"
                | "desconhecido"
                | "sem título"
                | "-"
        )
        || !row[7].trim().is_empty()
        || matches!(
            app.to_lowercase().as_str(),
            "unknown" | "unavailable" | "private" | "clovy" | "loginwindow" | "lock screen"
        )
        || filter::is_browser(app, Some(bundle))
        || filter::is_protected_video(app, None)
        || filter::app_is_ignored(app, Some(bundle), &settings.ignored_apps)
        || row[3..].iter().any(|s| {
            filter::has_private_window_marker(s)
                || s.to_lowercase()
                    .split(|c: char| !c.is_alphabetic())
                    .any(|word| matches!(word, "private" | "privado" | "privada" | "incognito"))
        }))
}

pub fn parse(csv: &str, range: Span, settings: &ActivitySettings) -> Result<Parsed, StoreError> {
    let mut out = Parsed::default();
    let mut seen = BTreeSet::new();
    records(csv, |fields| {
        let Some((a, b)) = interval(fields) else {
            out.errors += 1;
            return Ok(());
        };
        let span = (a.max(range.0), b.min(range.1));
        if span.0 >= span.1 {
            return Ok(());
        }
        if !allowed(fields, settings) {
            out.denied += 1;
            out.withheld.push(span);
            return Ok(());
        }
        let bundle = fields[4].trim().to_ascii_lowercase();
        if !seen.insert((a, b, bundle.clone())) {
            out.duplicates += 1;
            return Ok(());
        }
        out.rows.push(Record {
            span,
            app: fields[3].trim().to_owned(),
            bundle,
        });
        Ok(())
    })?;
    Ok(out)
}
