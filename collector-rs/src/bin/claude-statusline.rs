//! Claude Code `statusLine` command.
//!
//! Claude Code pipes a JSON status object to stdin on every status-line refresh.
//! We keep ONLY `rate_limits` (quota % and reset times) and write it to
//! ~/.cache/ai-usage/claude-rate-limits.json for the collector, then print a short
//! status line. Nothing else from the session (paths, transcript, ids) is stored.
//!
//! Must never fail loudly: any error just prints a minimal line and exits 0.
//! This runs on every status refresh, so it does the least work it can and
//! allocates almost nothing.

use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let mut buf = String::new();
    if std::io::stdin().read_to_string(&mut buf).is_err() {
        println!();
        return;
    }
    let Ok(data) = serde_json::from_str::<Value>(&buf) else {
        println!();
        return;
    };

    // Python: `data.get("rate_limits") or {}`, then `if rl:`. Only a non-empty
    // object counts; anything else is treated as absent.
    let limits = data
        .get("rate_limits")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty());

    if let Some(m) = limits {
        write_cache(&Value::Object((*m).clone()));
    }

    let model = data
        .get("model")
        .and_then(|m| m.get("display_name"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let mut parts: Vec<String> = Vec::with_capacity(2);
    if !model.is_empty() {
        parts.push(model.to_string());
    }
    if let Some(m) = limits {
        parts.push(format!(
            "5h {} · 7d {}",
            pct(m.get("five_hour")),
            pct(m.get("seven_day"))
        ));
    }
    println!("{}", parts.join(" · "));
}

/// `used_percentage` as a rounded "NN%", or "--" when it is missing or not a number.
/// Ties round to even, matching Python's `round()`, so a stray .5 prints the same
/// as it did before the port.
fn pct(window: Option<&Value>) -> String {
    let Some(n) = window.and_then(|w| w.get("used_percentage")).and_then(Value::as_number) else {
        return "--".to_string();
    };
    if let Some(i) = n.as_i64() {
        format!("{i}%")
    } else if let Some(f) = n.as_f64() {
        format!("{}%", f.round_ties_even() as i64)
    } else {
        "--".to_string()
    }
}

/// Replace the cache file atomically: write a temp file in the same directory,
/// then rename over the target. The collector may read it at any moment, and a
/// half-written file there would read as stale-or-broken Claude data.
///
/// Every failure is swallowed on purpose: a status line must not break the
/// session because a cache directory is read-only.
fn write_cache(limits: &Value) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = PathBuf::from(home).join(".cache/ai-usage");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let doc = json!({ "captured_at": now, "rate_limits": limits });

    // Unique per process, like the Python mkstemp, so two refreshes racing each
    // other cannot write the same temp file.
    let tmp = dir.join(format!(".rl-{}", std::process::id()));
    let out = dir.join("claude-rate-limits.json");

    if fs::write(&tmp, doc.to_string()).is_err() || fs::rename(&tmp, &out).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}
