//! Active refresh of the Claude quota.
//!
//! Claude Code reports its rate limits only while a session is running: `claude-statusline`
//! writes them from the CLI, `claude-wrapper` from the VS Code extension. Use neither for a
//! while and the card greys out, because nothing on the Mac knows the current number — the
//! other two providers have a CLI that can be asked at any time, Claude does not.
//!
//! A probe is one tiny headless Claude Code turn, run only to keep the `rate_limit_event`
//! it prints (the same event the VS Code wrapper reads). It is deliberately the smallest
//! turn that still produces one: Haiku, no tools, no MCP servers, a three-word system
//! prompt — about 800 cached input tokens, 4 output tokens, 2.5 seconds. It does spend a
//! sliver of the quota it reports, under 0.01 percentage points, which is why it is rate
//! limited here and never runs on the path of a request.

use crate::providers::{home, read_claude, statusline_file, which};
use crate::util::{logln, now_secs, round1};
use serde_json::{json, Map, Value};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Shortest gap between two probes, however many ask for one.
const MIN_GAP: Duration = Duration::from_secs(60);
/// After a failure (no network, signed out, no `claude` on PATH) wait longer: a probe that
/// cannot work must not turn into a retry loop.
const FAIL_GAP: Duration = Duration::from_secs(600);
/// Probe by itself once the newest Claude data is this old. The firmware greys a card at
/// 30 minutes (`STALE_S`), so this lands just inside and the card never actually greys.
const STALE_SECS: i64 = 25 * 60;
/// Hard deadline on the child. Normal runs take about 2.5 s.
const TIMEOUT: Duration = Duration::from_secs(60);
const WINDOWS: [&str; 2] = ["five_hour", "seven_day"];

/// When the next probe may start. `None` = now.
static GATE: Mutex<Option<Instant>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
static FRESH: AtomicBool = AtomicBool::new(false);

/// True once when a probe has written new data: the USB loop uses it to push straight
/// away instead of waiting for its next tick, so the display reacts to the button.
pub fn take_fresh() -> bool {
    FRESH.swap(false, Ordering::Relaxed)
}

/// Ask for a probe. Returns whether one started: a probe already running, or the gate not
/// yet open, is a normal no. Never blocks the caller — the run happens on its own thread.
pub fn request(reason: &str) -> bool {
    {
        let mut gate = GATE.lock().unwrap();
        if let Some(t) = *gate {
            if Instant::now() < t {
                return false;
            }
        }
        if RUNNING.swap(true, Ordering::SeqCst) {
            return false;
        }
        *gate = Some(Instant::now() + MIN_GAP);
    }
    let reason = reason.to_string();
    std::thread::spawn(move || {
        match run() {
            Ok(()) => {
                FRESH.store(true, Ordering::Relaxed);
                logln(format!("probe ({reason}): claude quota refreshed"));
            }
            Err(e) => {
                logln(format!("probe ({reason}) failed: {e}"));
                *GATE.lock().unwrap() = Some(Instant::now() + FAIL_GAP);
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    true
}

/// Probe when nothing has refreshed the Claude quota for a while. Called from the same
/// loop that polls Codex and Antigravity.
pub fn auto_if_stale() {
    let age = read_claude()
        .ok()
        .and_then(|v| v.get("updated_at").and_then(Value::as_i64))
        .map(|t| now_secs() - t);
    if age.is_none_or(|a| a >= STALE_SECS) {
        request("stale");
    }
}

fn run() -> io::Result<()> {
    let exe = which("claude").ok_or_else(|| io::Error::other("claude not found"))?;
    let mut child = Command::new(exe)
        .args([
            "--print",
            "--model",
            "haiku",
            "--output-format",
            "stream-json",
            "--verbose",
            // The three flags that keep this cheap and quiet: no tool schemas in the
            // prompt, no MCP servers started, no session file left behind.
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--system-prompt",
            "Reply with: ok",
            "hi",
        ])
        // A neutral directory: no project CLAUDE.md, settings or hooks get pulled in.
        .current_dir(home())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    // Watchdog: the read below has no timeout of its own, and a Claude Code that hangs
    // (waiting on a network that is not there) must not pin this thread for ever.
    let pid = child.id() as libc::pid_t;
    let done = Arc::new(AtomicBool::new(false));
    {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let deadline = Instant::now() + TIMEOUT;
            while Instant::now() < deadline {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            unsafe { libc::kill(pid, libc::SIGKILL) };
        });
    }

    let stdout = child.stdout.take().expect("piped");
    let mut limits: Option<Map<String, Value>> = None;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if line.contains("\"rate_limit_event\"") {
            if let Some(w) = windows_of(&line) {
                limits = Some(w); // keep the last one: later events are newer
            }
        }
    }
    done.store(true, Ordering::Relaxed);
    let status = child.wait()?;

    let Some(limits) = limits else {
        return Err(io::Error::other(format!(
            "claude exited {status} without a rate_limit_event"
        )));
    };
    write_cache(limits)
}

/// The windows of one `rate_limit_event`, in the shape `claude_from_statusline` reads.
/// `utilization` is a 0-1 fraction, `resetsAt` epoch seconds. This mirrors
/// claude-wrapper's `save()`; the two are kept apart so neither program depends on the
/// other, and both write the same file.
fn windows_of(line: &str) -> Option<Map<String, Value>> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
        return None;
    }
    let uw = v.pointer("/rate_limit_info/unifiedWindows")?.as_object()?;
    let mut out = Map::new();
    for k in WINDOWS {
        let Some(w) = uw.get(k) else { continue };
        let Some(u) = w
            .get("utilization")
            .and_then(Value::as_f64)
            .filter(|f| f.is_finite())
        else {
            continue;
        };
        let mut m = Map::new();
        m.insert(
            "used_percentage".into(),
            json!(round1(if u <= 1.0 { u * 100.0 } else { u })),
        );
        if let Some(r) = w.get("resetsAt").and_then(Value::as_i64) {
            m.insert("resets_at".into(), json!(r));
        }
        out.insert(k.to_string(), Value::Object(m));
    }
    (!out.is_empty()).then_some(out)
}

/// Merge into the file the statusline and the VS Code wrapper also write. An event may
/// carry only one window, so what is already there is kept.
fn write_cache(found: Map<String, Value>) -> io::Result<()> {
    let path = statusline_file();
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no cache directory"))?;
    fs::create_dir_all(dir)?;

    let mut limits = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|d| d.get("rate_limits").cloned())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    for (k, w) in found {
        limits[k] = w;
    }

    let doc = json!({"captured_at": now_secs(), "rate_limits": limits, "via": "probe"});
    let tmp = dir.join(format!(".rl-probe-{}", std::process::id()));
    fs::write(&tmp, doc.to_string())?;
    match fs::rename(&tmp, &path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}
