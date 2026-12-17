//! Process wrapper for the Claude Code VS Code extension (`claudeCode.claudeProcessWrapper`).
//!
//! The extension starts this program with the bundled Claude Code path as the first
//! argument and the CLI arguments after it. We start Claude Code with the same stdin and
//! stderr, copy its stdout through unchanged, and look only at `rate_limit_event` lines:
//! from those we keep the 5-hour and weekly quota (percent and reset time) and write them
//! to ~/.cache/ai-usage/claude-rate-limits.json, the file the collector already reads.
//! Nothing else from the stream is stored, logged or sent anywhere.
//!
//! Failure rule: the relay always wins. Any problem in reading quota is ignored, so the
//! extension keeps working even if the event format changes.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

const NEEDLE: &[u8] = b"\"rate_limit_event\"";
const MAX_LINE: usize = 256 * 1024; // longer lines are passed through, not inspected
const WINDOWS: [&str; 2] = ["five_hour", "seven_day"];

fn cache_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".cache/ai-usage/claude-rate-limits.json"))
}

/// One window from the stream: utilization is a 0-1 fraction, resetsAt epoch seconds.
fn window(v: &Value) -> Option<Value> {
    let u = v.get("utilization")?.as_f64()?;
    if !u.is_finite() {
        return None;
    }
    let pct = if u <= 1.0 { u * 100.0 } else { u };
    let mut w = Map::new();
    w.insert("used_percentage".into(), json!((pct * 10.0).round() / 10.0));
    if let Some(r) = v.get("resetsAt").and_then(Value::as_i64) {
        w.insert("resets_at".into(), json!(r));
    }
    Some(Value::Object(w))
}

/// Merge the windows of one event into the cache file (an event may carry only some).
fn save(line: &[u8]) {
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
    if v.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
        return;
    }
    let Some(uw) = v.pointer("/rate_limit_info/unifiedWindows").and_then(Value::as_object) else { return };
    let found: Vec<(&str, Value)> =
        WINDOWS.iter().filter_map(|k| uw.get(*k).and_then(window).map(|w| (*k, w))).collect();
    if found.is_empty() {
        return;
    }
    let Some(path) = cache_file() else { return };
    let mut limits = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|d| d.get("rate_limits").cloned())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    for (k, w) in found {
        limits[k] = w;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let doc = json!({"captured_at": now, "rate_limits": limits, "via": "vscode"});
    let Some(dir) = path.parent() else { return };
    let _ = fs::create_dir_all(dir);
    let tmp = dir.join(format!(".rl-wrap-{}", std::process::id()));
    if fs::write(&tmp, doc.to_string()).is_ok() && fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn main() {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    // The bundled path comes first "if there is one"; otherwise use claude from PATH.
    let prog = match args.first() {
        Some(a) if !a.to_string_lossy().starts_with('-') => args.remove(0),
        _ => "claude".into(),
    };
    let mut child = match Command::new(&prog).args(&args).stdout(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("claude-usage-wrapper: cannot start {}: {e}", prog.to_string_lossy());
            exit(127);
        }
    };
    let pid = child.id() as libc::pid_t;

    // Pass stop signals on to Claude Code, so closing a session never leaves it running.
    if let Ok(mut sigs) = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP, SIGQUIT]) {
        std::thread::spawn(move || {
            for s in sigs.forever() {
                unsafe { libc::kill(pid, s) };
            }
        });
    }

    let mut from = child.stdout.take().expect("piped stdout");
    let mut to = unsafe { File::from_raw_fd(1) }; // unbuffered: every chunk goes out at once
    let mut buf = vec![0u8; 64 * 1024];
    let mut line: Vec<u8> = Vec::with_capacity(4096);
    let mut skip = false; // current line is over MAX_LINE

    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if to.write_all(&buf[..n]).is_err() {
            unsafe { libc::kill(pid, SIGTERM) }; // the extension went away
            break;
        }
        for part in buf[..n].split_inclusive(|b| *b == b'\n') {
            let done = part.last() == Some(&b'\n');
            if !skip {
                if line.len() + part.len() > MAX_LINE {
                    skip = true;
                    line.clear();
                } else {
                    line.extend_from_slice(part);
                }
            }
            if done {
                if !skip && line.windows(NEEDLE.len()).any(|w| w == NEEDLE) {
                    save(&line);
                }
                line.clear();
                skip = false;
            }
        }
    }
    drop(to);
    let code = match child.wait() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(1)),
        Err(_) => 1,
    };
    exit(code);
}
