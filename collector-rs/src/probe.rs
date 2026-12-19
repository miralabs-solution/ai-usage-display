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
    if !claim(Instant::now()) {
        return false;
    }
    let reason = reason.to_string();
    std::thread::spawn(move || {
        let outcome = run();
        match &outcome {
            Ok(()) => {
                FRESH.store(true, Ordering::Relaxed);
                logln(format!("probe ({reason}): claude quota refreshed"));
            }
            Err(e) => logln(format!("probe ({reason}) failed: {e}")),
        }
        finish(Instant::now(), outcome.is_ok());
    });
    true
}

/// Take the right to run one probe, as of `now`. False means someone else holds it, or
/// the gate from the last one has not opened yet. Split out from `request` so the rule
/// can be tested without starting a child process.
fn claim(now: Instant) -> bool {
    let mut gate = GATE.lock().unwrap();
    if (*gate).is_some_and(|open_at| now < open_at) {
        return false;
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    *gate = Some(now + MIN_GAP);
    true
}

/// Give the right back once the probe has finished. A failure pushes the gate out to
/// `FAIL_GAP`, so a probe that cannot work does not become a retry loop.
fn finish(now: Instant, ok: bool) {
    if !ok {
        *GATE.lock().unwrap() = Some(now + FAIL_GAP);
    }
    RUNNING.store(false, Ordering::SeqCst);
}

/// Probe when nothing has refreshed the Claude quota for a while. Called from the same
/// loop that polls Codex and Antigravity.
pub fn auto_if_stale() {
    let age = read_claude()
        .ok()
        .and_then(|v| v.get("updated_at").and_then(Value::as_i64))
        .map(|t| now_secs() - t);
    if is_stale(age) {
        request("stale");
    }
}

/// Whether Claude data of this age (seconds, `None` = no data at all) is old enough to
/// probe for on its own.
fn is_stale(age: Option<i64>) -> bool {
    age.is_none_or(|a| a >= STALE_SECS)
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
    write_cache_at(&statusline_file(), found)
}

/// The body of `write_cache`, against a given path so a test can point it at a temp dir.
fn write_cache_at(path: &std::path::Path, found: Map<String, Value>) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no cache directory"))?;
    fs::create_dir_all(dir)?;

    let mut limits = fs::read(path)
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
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A throwaway directory under the system temp dir. No test crate is pulled in for
    /// this: the collector has no dev-dependencies and does not need one for a mkdir.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::AtomicU32;
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "ai-usage-probe-test-{}-{tag}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn join(&self, s: &str) -> PathBuf {
            self.0.join(s)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn event(windows: Value) -> String {
        json!({"type": "rate_limit_event", "rate_limit_info": {"unifiedWindows": windows}})
            .to_string()
    }

    fn used(w: &Map<String, Value>, key: &str) -> f64 {
        w[key]["used_percentage"].as_f64().unwrap()
    }

    /// One field of one window, out of a written cache file.
    fn cached<'a>(doc: &'a Value, window: &str, field: &str) -> &'a Value {
        &doc["rate_limits"][window][field]
    }

    #[test]
    fn reads_both_windows_from_an_event() {
        let line = event(json!({
            "five_hour": {"utilization": 0.1234, "resetsAt": 1797497400i64},
            "seven_day": {"utilization": 0.04, "resetsAt": 1798059600i64},
        }));
        let w = windows_of(&line).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(used(&w, "five_hour"), 12.3);
        assert_eq!(w["five_hour"]["resets_at"], json!(1797497400i64));
        assert_eq!(used(&w, "seven_day"), 4.0);
        assert_eq!(w["seven_day"]["resets_at"], json!(1798059600i64));
    }

    #[test]
    fn utilization_above_one_is_already_a_percentage() {
        let w = windows_of(&event(json!({"five_hour": {"utilization": 37.5}}))).unwrap();
        assert_eq!(used(&w, "five_hour"), 37.5);
        // Exactly 1.0 stays a fraction: 100% used, not 1%.
        let w = windows_of(&event(json!({"five_hour": {"utilization": 1.0}}))).unwrap();
        assert_eq!(used(&w, "five_hour"), 100.0);
    }

    #[test]
    fn a_window_without_a_reset_time_still_counts() {
        let w = windows_of(&event(json!({"five_hour": {"utilization": 0.5}}))).unwrap();
        assert_eq!(used(&w, "five_hour"), 50.0);
        assert!(w["five_hour"].get("resets_at").is_none());
    }

    #[test]
    fn windows_we_do_not_show_are_dropped() {
        let line = event(json!({
            "five_hour": {"utilization": 0.5},
            "opus_week": {"utilization": 0.9},
        }));
        let w = windows_of(&line).unwrap();
        assert_eq!(w.keys().collect::<Vec<_>>(), ["five_hour"]);
    }

    #[test]
    fn nothing_usable_is_none() {
        // Not a rate_limit_event.
        assert!(windows_of(&json!({"type": "assistant", "x": 1}).to_string()).is_none());
        // Not JSON at all — the line filter in `run` matches on text, so this can reach us.
        assert!(windows_of("{\"type\": \"rate_limit_event\" ...truncated").is_none());
        // Event without the windows object.
        assert!(windows_of(&json!({"type": "rate_limit_event"}).to_string()).is_none());
        // Empty windows object.
        assert!(windows_of(&event(json!({}))).is_none());
        // Utilization missing, null, or not a number.
        assert!(windows_of(&event(json!({"five_hour": {"resetsAt": 1}}))).is_none());
        assert!(windows_of(&event(json!({"five_hour": {"utilization": null}}))).is_none());
        assert!(windows_of(&event(json!({"five_hour": {"utilization": "0.5"}}))).is_none());
    }

    #[test]
    fn writes_a_fresh_cache_file_and_its_directory() {
        let d = TempDir::new("fresh");
        let path = d.join("nested/claude-rate-limits.json");
        let w = windows_of(&event(json!({"five_hour": {"utilization": 0.2}}))).unwrap();
        write_cache_at(&path, w).unwrap();

        let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(doc["via"], "probe");
        assert_eq!(*cached(&doc, "five_hour", "used_percentage"), json!(20.0));
        let age = now_secs() - doc["captured_at"].as_i64().unwrap();
        assert!((0..5).contains(&age), "captured_at {age}s off");
        // The temp file it renames from must not be left behind.
        let left: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "claude-rate-limits.json")
            .collect();
        assert!(left.is_empty(), "leftovers: {left:?}");
    }

    #[test]
    fn keeps_a_window_the_event_did_not_carry() {
        let d = TempDir::new("merge");
        let path = d.join("claude-rate-limits.json");
        let reset = 1798059600i64;
        fs::write(
            &path,
            json!({"captured_at": 1, "via": "statusline", "rate_limits": {
                "five_hour": {"used_percentage": 99.0},
                "seven_day": {"used_percentage": 4.0, "resets_at": reset},
            }})
            .to_string(),
        )
        .unwrap();

        let w = windows_of(&event(json!({"five_hour": {"utilization": 0.07}}))).unwrap();
        write_cache_at(&path, w).unwrap();

        let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(*cached(&doc, "five_hour", "used_percentage"), json!(7.0));
        assert_eq!(*cached(&doc, "seven_day", "used_percentage"), json!(4.0));
        assert_eq!(*cached(&doc, "seven_day", "resets_at"), json!(reset));
        assert_eq!(doc["via"], "probe");
    }

    #[test]
    fn an_unreadable_old_file_is_replaced_not_obeyed() {
        for old in ["", "not json at all", r#"{"rate_limits": "nonsense"}"#] {
            let d = TempDir::new("corrupt");
            let path = d.join("claude-rate-limits.json");
            fs::write(&path, old).unwrap();
            let w = windows_of(&event(json!({"seven_day": {"utilization": 0.5}}))).unwrap();
            write_cache_at(&path, w).unwrap();
            let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(*cached(&doc, "seven_day", "used_percentage"), json!(50.0));
            assert!(doc["rate_limits"].get("five_hour").is_none());
        }
    }

    #[test]
    fn stale_only_once_the_number_is_old_enough() {
        assert!(is_stale(None), "no data at all is stale");
        assert!(!is_stale(Some(0)));
        assert!(!is_stale(Some(STALE_SECS - 1)));
        assert!(is_stale(Some(STALE_SECS)));
    }

    /// Just inside the firmware's 30 min (`STALE_S`), so the card never actually greys.
    const _: () = assert!(STALE_SECS < 30 * 60);

    #[test]
    fn fresh_flag_fires_once() {
        FRESH.store(true, Ordering::Relaxed);
        assert!(take_fresh());
        assert!(!take_fresh());
    }

    /// One test for the whole gate: `claim`/`finish` work on process-wide statics, so
    /// splitting this up would let the cases race each other.
    #[test]
    fn the_gate_allows_one_probe_at_a_time_and_backs_off_after_a_failure() {
        *GATE.lock().unwrap() = None;
        RUNNING.store(false, Ordering::SeqCst);
        let t0 = Instant::now();

        assert!(claim(t0), "first ask runs");
        assert!(!claim(t0), "the gate is shut right behind it");
        assert!(
            !claim(t0 + MIN_GAP + Duration::from_secs(1)),
            "single flight: even past the gap, not while one is still running"
        );
        finish(t0, true);

        assert!(!claim(t0), "gate is shut right after a run");
        assert!(!claim(t0 + MIN_GAP - Duration::from_millis(1)));
        let t1 = t0 + MIN_GAP;
        assert!(claim(t1), "gate opens again after MIN_GAP");

        finish(t1, false);
        assert!(!claim(t1 + MIN_GAP), "a failure holds it shut past MIN_GAP");
        let t2 = t1 + FAIL_GAP;
        assert!(claim(t2), "and opens again after FAIL_GAP");
        finish(t2, true);

        *GATE.lock().unwrap() = None;
        RUNNING.store(false, Ordering::SeqCst);
    }
}
