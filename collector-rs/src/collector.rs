//! Aggregates the three providers into the served document.

use crate::providers::{read_agy, read_claude, read_codex};
use crate::util::{clip_err, now_secs};
use serde_json::{json, Value};
use std::io;
use std::sync::Mutex;

pub struct Collector {
    pub show_agy_3p: bool,
    providers: Mutex<Vec<Value>>,
}

/// One provider entry, with the failure folded in rather than raised: one CLI being down
/// must not stop the other two from reaching the display.
fn safe(name: &str, f: impl FnOnce() -> io::Result<Value>) -> Value {
    match f() {
        Ok(v) => merge(json!({"name": name, "ok": true}), v),
        Err(e) => not_ok(name, clip_err(e)),
    }
}

/// Most people use one or two of the three. A provider that is simply not installed is the
/// normal state, not a failure, and the display says so differently — so tell it which this is.
/// Sniffing the message is crude, but the alternative is an error type threaded through every
/// reader for one bit of information.
fn absent(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    ["not found", "no such file", "no rate_limits", "no cachedusageutilization"]
        .iter()
        .any(|m| e.contains(m))
}

fn not_ok(name: &str, err: String) -> Value {
    json!({"name": name, "ok": false, "absent": absent(&err), "error": err})
}

fn merge(mut base: Value, extra: Value) -> Value {
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    base
}

impl Collector {
    pub fn new(show_agy_3p: bool) -> Self {
        Self {
            show_agy_3p,
            providers: Mutex::new(Vec::new()),
        }
    }

    pub fn refresh(&self) {
        let mut providers = vec![safe("CLAUDE", read_claude), safe("CODEX", read_codex)];
        match read_agy() {
            Ok((gemini, third)) => {
                providers.push(merge(json!({"name": "GEMINI", "ok": true}), gemini));
                if self.show_agy_3p {
                    providers.push(merge(json!({"name": "AGY 3P", "ok": true}), third));
                }
            }
            Err(e) => providers.push(not_ok("GEMINI", clip_err(e))),
        }
        *self.providers.lock().unwrap() = providers;
    }

    /// Codex and Gemini come from the last refresh (they run a CLI); Claude is only a small
    /// file read, so it is read fresh on every request for near-real-time data.
    pub fn snapshot(&self) -> Vec<u8> {
        let claude = safe("CLAUDE", read_claude);
        let providers: Vec<Value> = {
            let held = self.providers.lock().unwrap();
            held.iter()
                .map(|p| {
                    if p.get("name").and_then(Value::as_str) == Some("CLAUDE") {
                        claude.clone()
                    } else {
                        p.clone()
                    }
                })
                .collect()
        };
        json!({"generated_at": now_secs(), "providers": providers})
            .to_string()
            .into_bytes()
    }
}
