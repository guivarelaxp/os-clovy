//! One-shot activity exports use the same authenticated stream as stdio.
//! Buffer through the final authorization check before emitting any rows.
use super::{channel, stdio};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    io::{BufReader, Write},
    time::Duration,
};

const COLLECTIONS: [(&str, &str); 4] = [
    ("sessions", "totalSessions"),
    ("events", "totalEvents"),
    ("tags", "totalTags"),
    ("gaps", "totalGaps"),
];
const INCOMPLETE: &str =
    "clovy-mcp: incomplete activity report. Check access and restart the query.";
const USAGE: &str = "clovy-mcp activity report|sessions|events|tags --dir <MCP directory> \
    [--from <RFC3339>] [--to <RFC3339>] [--time-zone <IANA>] [--app <name>] \
    [--project <name>] [--tag <name>] [--format text|json|csv]";

#[cfg(unix)]
fn handle_interrupt() {
    extern "C" fn stop(signal: libc::c_int) {
        const MSG: &[u8] = b"clovy-mcp: incomplete activity report (interrupted)\n";
        // Only async-signal-safe functions. No allocations or buffered locks.
        unsafe {
            libc::write(libc::STDERR_FILENO, MSG.as_ptr().cast(), MSG.len());
            libc::_exit(128 + signal)
        }
    }
    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
    }
}

pub fn run(args: &[String]) -> i32 {
    #[cfg(unix)]
    handle_interrupt();
    let Some((args, format, dir)) = parse(args) else {
        eprintln!("{INCOMPLETE}\n{USAGE}");
        return 2;
    };
    if stdio::production_data_refusal(dir.as_ref()).is_none() {
        if let Some(document) = read(dir, args) {
            let output = match format {
                "json" => format!("{document}\n"),
                "csv" => csv(&document),
                _ => text(&document),
            };
            let mut out = std::io::stdout().lock();
            if out
                .write_all(output.as_bytes())
                .and_then(|_| out.flush())
                .is_ok()
            {
                return 0;
            }
        }
    }
    eprintln!("{INCOMPLETE}");
    1
}
fn parse(args: &[String]) -> Option<(Value, &str, &str)> {
    let mut it = args.iter().map(String::as_str);
    let mut params = json!({});
    let (mut dir, mut format) = (None, None);
    while let Some(arg) = it.next() {
        if arg == "activity" && params.get("view").is_none() {
            let view = it.next()?;
            if !matches!(view, "report" | "sessions" | "events" | "tags") {
                return None;
            }
            params["view"] = json!(view);
            continue;
        }
        let (flag, value) = match arg.split_once('=') {
            Some(pair) => pair,
            None => (arg, it.next()?),
        };
        if value.trim().is_empty() {
            return None;
        }
        match flag {
            "--dir" if dir.is_none() => dir = Some(value),
            "--format" if format.is_none() && matches!(value, "text" | "json" | "csv") => {
                format = Some(value)
            }
            "--from" | "--to" | "--app" | "--project" | "--tag" | "--time-zone" => {
                let key = if flag == "--time-zone" {
                    "timeZone"
                } else {
                    &flag[2..]
                };
                if params.get(key).is_some() {
                    return None;
                }
                params[key] = json!(value);
            }
            _ => return None,
        }
    }
    params.get("view")?;
    Some((params, format.unwrap_or("text"), dir?))
}

fn read(dir: &str, mut args: Value) -> Option<Value> {
    let stream = channel::connect(dir.as_ref()).ok()?;
    let timeout = Some(Duration::from_secs(120));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    let mut relay = BufReader::new(stream);
    let mut seen = HashSet::new();
    let mut result = Value::Null;
    for id in 1..=u64::MAX {
        let request = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "get_activity_report", "arguments": args}
        });
        let bytes = serde_json::to_vec(&request).ok()?;
        if bytes.len() + 1 > channel::MAX_LINE_BYTES {
            return None;
        }
        let out = relay.get_mut();
        out.write_all(&bytes).ok()?;
        out.write_all(b"\n").ok()?;
        out.flush().ok()?;
        let stdio::InputLine::Line(line) =
            stdio::read_bounded_line(&mut relay, channel::MAX_LINE_BYTES).ok()??
        else {
            return None;
        };
        let reply: Value = serde_json::from_slice(&line).ok()?;
        let body = &reply["result"];
        if reply["jsonrpc"] != "2.0"
            || reply["id"] != id
            || reply.get("error").is_some()
            || body["isError"] == true
        {
            return None;
        }
        let mut page: Value = serde_json::from_str(body["content"][0]["text"].as_str()?).ok()?;
        let more = page["hasMore"].as_bool()?;
        if page["view"] != args["view"] || page["complete"] != !more || page["truncated"] != more {
            return None;
        }
        let next = page.get("nextCursor")?.clone();
        let chunks = page
            .as_object_mut()?
            .remove("continuations")
            .unwrap_or(json!([]));
        if id == 1 {
            page["totals"]["foregroundMs"].as_i64()?;
            page["coverage"].as_object()?;
            page["timeZone"].as_str()?;
            page["from"].as_str()?;
            page["to"].as_str()?;
            page["sources"].as_object()?;
            page["limitations"].as_array()?;
            result = page;
        } else {
            // Dictation retention moves with each real request. The host
            // independently revalidates its authority, counts and visible days.
            if let Some(source) = page.pointer_mut("/sources/dictations/availableFrom") {
                *source = result["sources"]["dictations"]["availableFrom"].clone();
            }
            for field in [
                "from",
                "to",
                "timeZone",
                "coverage",
                "revision",
                "sources",
                "limitations",
            ] {
                if result[field] != page[field] {
                    return None;
                }
            }
            let mut progress = false;
            for (field, count) in COLLECTIONS {
                if page[count] != result[count] {
                    return None;
                }
                if let Some(rows) = page.get_mut(field) {
                    let rows = rows.as_array_mut()?;
                    progress |= !rows.is_empty();
                    result[field].as_array_mut()?.append(rows);
                }
            }
            if !progress && chunks.as_array()?.is_empty() {
                return None;
            }
        }
        for part in chunks.as_array()? {
            append(&mut result, part)?;
        }
        if !more {
            if !next.is_null() {
                return None;
            }
            for (field, count) in COLLECTIONS {
                if result.get(field).is_some() || result.get(count).is_some() {
                    let records = result[field].as_array()?;
                    if records.len() as u64 != result[count].as_u64()? {
                        return None;
                    }
                    validate_records(field, records)?;
                }
            }
            let field = match result["view"].as_str()? {
                "report" => "sessions",
                s => s,
            };
            result[field].as_array()?;
            result["nextCursor"] = Value::Null;
            result["hasMore"] = json!(false);
            result["truncated"] = json!(false);
            result["complete"] = json!(true);
            return Some(result);
        }
        let token = next.as_str()?;
        if token.trim().is_empty() || !seen.insert(token.to_owned()) {
            return None;
        }
        args["cursor"] = next;
    }
    None
}

// A repeated page can satisfy the advertised count while replacing a
// missing row. Validate logical keys once all split strings are complete.
// Inferred gaps can be split into multiple ranges sharing a source ID.
fn validate_records(collection: &str, rows: &[Value]) -> Option<()> {
    let mut keys = HashSet::new();
    for row in rows {
        let key = match collection {
            "tags" => (row["tag"].as_str()?, "", 0, 0, 0),
            "sessions" => ("", "", row["id"].as_i64()?, 0, 0),
            "events" => (
                "",
                "",
                row["sessionId"].as_i64()?,
                row["startMs"].as_i64()?,
                row["endMs"].as_i64()?,
            ),
            "gaps" => (
                row["startedAt"].as_str()?,
                row["endedAt"].as_str()?,
                row["id"].as_i64()?,
                0,
                0,
            ),
            _ => return None,
        };
        if !keys.insert(key) {
            return None;
        }
    }
    Some(())
}

fn append(document: &mut Value, part: &Value) -> Option<()> {
    let path = part["path"].as_str()?;
    let target = document.pointer_mut(path)?;
    match target {
        Value::String(s) if s.chars().count() as u64 == part["offset"].as_u64()? => {
            s.push_str(part["text"].as_str()?)
        }
        Value::Array(a) if a.len() as u64 == part["index"].as_u64()? => {
            a.push(part.get("value")?.clone())
        }
        _ => return None,
    }
    Some(())
}

fn text(doc: &Value) -> String {
    let mut output = format!(
        "{}  {} to {} ({})\nTotals {}\nCoverage {}\nSources {}\nLimitations {}\n",
        doc["view"],
        doc["from"],
        doc["to"],
        doc["timeZone"],
        doc["totals"],
        doc["coverage"],
        doc["sources"],
        doc["limitations"]
    );
    for (name, _) in COLLECTIONS {
        if let Some(rows) = doc[name].as_array() {
            for row in rows {
                output.push_str(&format!("{name} {row}\n"));
            }
        }
    }
    output
}
fn cell(value: &str) -> String {
    let trimmed =
        value.trim_start_matches(|c: char| c.is_whitespace() || c.is_control() || c == '\u{feff}');
    let prefix = if trimmed.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}
fn csv(doc: &Value) -> String {
    let fields = [
        "id",
        "sessionId",
        "startedAt",
        "endedAt",
        "startMs",
        "endMs",
        "app",
        "category",
        "active",
        "project",
        "projects",
        "tag",
        "tags",
        "origin",
        "confidence",
        "interruption",
        "kind",
        "pauseReason",
        "minutes",
        "ongoing",
        "foregroundMs",
        "from",
        "to",
        "timeZone",
        "totals",
        "coverage",
        "sources",
        "limitations",
    ];
    let mut output = format!("collection,{}\r\n", fields.join(","));
    let mut line = |kind: &str, row: &Value| {
        output.push_str(kind);
        for key in fields {
            output.push(',');
            if kind == "report" && key == "tags" {
                continue;
            }
            match &row[key] {
                Value::Null => {}
                Value::String(s) => output.push_str(&cell(s)),
                other => output.push_str(&cell(&other.to_string())),
            }
        }
        output.push_str("\r\n");
    };
    line("report", doc);
    for (name, _) in COLLECTIONS {
        if let Some(rows) = doc[name].as_array() {
            for row in rows {
                line(name, row);
            }
        }
    }
    output
}
