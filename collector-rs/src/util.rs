//! Shared helpers: time parsing, quota-window normalisation, Python-compatible rounding.

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn now_secs() -> i64 {
    now_f64() as i64
}

/// Python's `round()`: half-to-even. Used wherever the Python collector rounded, so the
/// numbers the display shows do not shift by one on a tie.
pub fn pyround(v: f64) -> i64 {
    v.round_ties_even() as i64
}

pub fn round1(v: f64) -> f64 {
    (v * 10.0).round_ties_even() / 10.0
}

/// `datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()`.
///
/// A string carrying an offset is absolute. A string without one is local time, which is
/// what Python does with a naive `datetime`; it has not been seen in practice (every
/// source sends UTC) but matching it keeps the port honest.
pub fn iso_to_epoch(s: &str) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let t = s.replace('Z', "+00:00");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&t) {
        return Some(dt.timestamp());
    }
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(&t, f) {
            return local_epoch(n);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(&t, "%Y-%m-%d") {
        return local_epoch(d.and_hms_opt(0, 0, 0)?);
    }
    None
}

fn local_epoch(n: NaiveDateTime) -> Option<i64> {
    Local.from_local_datetime(&n).earliest().map(|d| d.timestamp())
}

/// `resets_at` may be epoch seconds, epoch milliseconds, or an ISO string.
pub fn to_epoch(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => {
            let f = n.as_f64()?;
            Some(if f > 1e12 { (f / 1000.0) as i64 } else { f as i64 })
        }
        Value::String(s) => iso_to_epoch(s),
        _ => None,
    }
}

/// Normalise one quota window. If the reset time has passed, the quota is fresh — the
/// display must show 0%, not a stale high number. The firmware applies the same rule.
pub fn window(used: Option<f64>, resets_at: Option<i64>) -> Value {
    let now = now_f64();
    let expired = resets_at.is_some_and(|r| (r as f64) <= now);
    json!({
        "used": if expired { Some(0) } else { used.map(pyround) },
        "resets_at": if expired { None } else { resets_at },
        "expired": expired,
    })
}

/// `v.get(key)` as f64, treating a missing key, null or a non-number as absent.
pub fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key)?.as_f64()
}

/// `d.get(key) or {}` — a missing key, null or non-object all collapse to an empty object.
pub fn obj<'a>(v: &'a Value, key: &str) -> &'a Value {
    const EMPTY: &Value = &Value::Null;
    match v.get(key) {
        Some(x) if x.is_object() => x,
        _ => EMPTY,
    }
}

pub fn is_empty_obj(v: &Value) -> bool {
    v.as_object().is_none_or(|m| m.is_empty())
}

/// Python's `str(e)[:120]` on an error message, counting characters not bytes.
pub fn clip_err(e: impl std::fmt::Display) -> String {
    e.to_string().chars().take(120).collect()
}

/// Print one line and flush it.
///
/// Under launchd stdout is a file, so Rust block-buffers it and the service's log would
/// stay empty until the buffer filled — these lines are rare and are exactly what you go
/// looking for when the display stops updating. The Python version passed `-u` for this.
pub fn logln(msg: impl std::fmt::Display) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}
