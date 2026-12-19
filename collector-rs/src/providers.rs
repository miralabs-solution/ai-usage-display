//! The three quota sources. None of them handles a token: each CLI does its own auth, so
//! these stay subprocess calls on purpose (see ../RUST-MIGRATION.md).

use crate::util::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// launchd starts with a minimal PATH; add the usual install locations, as the Python
/// collector did at import time.
pub fn fix_path() {
    let extra = [
        home().join(".local/bin").to_string_lossy().into_owned(),
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        std::env::var("PATH").unwrap_or_default(),
    ];
    std::env::set_var("PATH", extra.join(":"));
}

/// `shutil.which`: first executable of that name on PATH.
pub fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|c| is_exec(c))
    })
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn read_json(path: &Path) -> io::Result<Value> {
    let s = fs::read_to_string(path)?;
    serde_json::from_str(&s).map_err(io::Error::other)
}

fn mtime_secs(p: &Path) -> io::Result<i64> {
    let t = fs::metadata(p)?.modified()?;
    Ok(t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0))
}

// ---------------------------------------------------------------- Claude Code

pub fn statusline_file() -> PathBuf {
    home().join(".cache/ai-usage/claude-rate-limits.json")
}

/// Written by whichever of the three saw the quota last: `claude-statusline` in the CLI,
/// `claude-wrapper` in VS Code, or a probe (see probe.rs). `via` says which; older files
/// have no `via` and came from the statusline.
fn claude_from_statusline() -> io::Result<Value> {
    let d = read_json(&statusline_file())?;
    let rl = obj(&d, "rate_limits");
    let (fh, sd) = (obj(rl, "five_hour"), obj(rl, "seven_day"));
    if is_empty_obj(fh) && is_empty_obj(sd) {
        return Err(io::Error::other("statusline file has no rate_limits"));
    }
    Ok(json!({
        "updated_at": d.get("captured_at").cloned().unwrap_or(Value::Null),
        "five_hour": window(num(fh, "used_percentage"), to_epoch(fh.get("resets_at"))),
        "weekly": window(num(sd, "used_percentage"), to_epoch(sd.get("resets_at"))),
        "source": d.get("via").and_then(Value::as_str).unwrap_or("statusline"),
    }))
}

/// `~/.claude.json` cache: only refreshed now and then by Claude Code.
fn claude_from_cache() -> io::Result<Value> {
    let d = read_json(&home().join(".claude.json"))?;
    let cache = obj(&d, "cachedUsageUtilization");
    let u = obj(cache, "utilization");
    let (fh, sd) = (obj(u, "five_hour"), obj(u, "seven_day"));
    if is_empty_obj(fh) && is_empty_obj(sd) {
        return Err(io::Error::other(
            "no cachedUsageUtilization yet (open Claude Code once)",
        ));
    }
    let fetched = num(cache, "fetchedAtMs");
    Ok(json!({
        "updated_at": fetched.filter(|v| *v != 0.0).map(|v| (v / 1000.0) as i64),
        "five_hour": window(num(fh, "utilization"), iso_at(fh)),
        "weekly": window(num(sd, "utilization"), iso_at(sd)),
        "source": "cache",
    }))
}

fn iso_at(w: &Value) -> Option<i64> {
    w.get("resets_at").and_then(Value::as_str).and_then(iso_to_epoch)
}

/// Newest of the two sources wins.
pub fn read_claude() -> io::Result<Value> {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for r in [claude_from_statusline(), claude_from_cache()] {
        match r {
            Ok(v) => found.push(v),
            Err(e) => errors.push(e.to_string()),
        }
    }
    found
        .into_iter()
        .max_by_key(|d| d.get("updated_at").and_then(Value::as_i64).unwrap_or(0))
        .ok_or_else(|| io::Error::other(errors.join("; ")))
}

// ---------------------------------------------------------------------- Codex

/// `codex app-server` speaks JSON-RPC over stdio (no `--stdio` flag; it is the default).
/// It also prints a harmless `multi_agent is deprecated` line on stderr, which is why
/// stderr is discarded rather than reported.
fn codex_live(timeout: Duration) -> io::Result<Value> {
    let exe = which("codex").ok_or_else(|| io::Error::other("codex not found"))?;
    let mut p = Command::new(exe)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = p.stdin.take().expect("piped");
    let stdout = p.stdout.take().expect("piped");

    // Read lines on a thread so the timeout below is a real deadline: the Python version
    // used select() for the same reason.
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });

    let send = |w: &mut dyn Write, m: Value| -> io::Result<()> {
        w.write_all(m.to_string().as_bytes())?;
        w.write_all(b"\n")?;
        w.flush()
    };
    let out = (|| -> io::Result<Value> {
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                   "params":{"clientInfo":{"name":"ai-usage-display","version":"0.1"}}}),
        )?;
        let deadline = Instant::now() + timeout;
        let mut sent_read = false;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Ok(line) = rx.recv_timeout(left.min(Duration::from_millis(500))) else {
                if rx.try_recv().is_err() && Instant::now() >= deadline {
                    break;
                }
                continue;
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = msg.get("id").and_then(Value::as_i64);
            if id == Some(1) && !sent_read {
                send(&mut stdin, json!({"jsonrpc":"2.0","method":"initialized"}))?;
                send(&mut stdin, json!({"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read"}))?;
                sent_read = true;
            } else if id == Some(2) {
                if let Some(e) = msg.get("error") {
                    return Err(io::Error::other(format!("rateLimits/read: {e}")));
                }
                let rl = obj(obj(&msg, "result"), "rateLimits");
                let (pri, sec) = (obj(rl, "primary"), obj(rl, "secondary"));
                return Ok(json!({
                    "updated_at": now_secs(),
                    "five_hour": window(num(pri, "usedPercent"), to_epoch(pri.get("resetsAt"))),
                    "weekly": window(num(sec, "usedPercent"), to_epoch(sec.get("resetsAt"))),
                }));
            }
        }
        Err(io::Error::other("codex app-server timed out"))
    })();

    let _ = p.kill();
    let _ = p.wait();
    out
}

/// Fallback: the last `rate_limits` written into a session log. Stale between uses.
fn codex_from_sessions() -> io::Result<Value> {
    let root = home().join(".codex/sessions");
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    collect_jsonl(&root, &mut files);
    files.sort_by_key(|f| std::cmp::Reverse(f.0));

    for (mtime, path) in files.into_iter().take(5) {
        let Ok(mut f) = fs::File::open(&path) else { continue };
        // Session logs reach hundreds of MB, and this fallback runs every refresh for as long
        // as Codex is gone. rate_limits events recur, so the tail holds the one we want.
        const TAIL: u64 = 1 << 20;
        let size = f.metadata().map(|m| m.len()).unwrap_or(0);
        let mut partial_first_line = false;
        if size > TAIL {
            if f.seek(SeekFrom::Start(size - TAIL)).is_err() {
                continue;
            }
            partial_first_line = true; // the seek landed mid-line
        }
        let mut last: Option<String> = None;
        for (i, line) in BufReader::new(f).lines().map_while(Result::ok).enumerate() {
            if i == 0 && partial_first_line {
                continue;
            }
            if line.contains("\"rate_limits\"") {
                last = Some(line);
            }
        }
        let Some(line) = last else { continue };
        let msg: Value = serde_json::from_str(&line).map_err(io::Error::other)?;
        let holder = if msg.get("payload").is_some_and(Value::is_object) {
            obj(&msg, "payload")
        } else {
            &msg
        };
        let rl = obj(holder, "rate_limits");
        let (pri, sec) = (obj(rl, "primary"), obj(rl, "secondary"));
        return Ok(json!({
            "updated_at": mtime,
            "five_hour": window(num(pri, "used_percent"), to_epoch(pri.get("resets_at"))),
            "weekly": window(num(sec, "used_percent"), to_epoch(sec.get("resets_at"))),
        }));
    }
    Err(io::Error::other("no rate_limits in ~/.codex/sessions"))
}

fn collect_jsonl(dir: &Path, out: &mut Vec<(i64, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => collect_jsonl(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => {
                if let Ok(m) = mtime_secs(&p) {
                    out.push((m, p));
                }
            }
            _ => {}
        }
    }
}

pub fn read_codex() -> io::Result<Value> {
    match codex_live(Duration::from_secs(20)) {
        Ok(v) => Ok(v),
        Err(_) => {
            let mut d = codex_from_sessions()?;
            d["source"] = json!("sessions");
            Ok(d)
        }
    }
}

// ------------------------------------------------------------ Antigravity (agy)

/// `agy usage --json` reports a *remaining* fraction; the display shows used %.
pub fn read_agy() -> io::Result<(Value, Value)> {
    let exe = which("agy").ok_or_else(|| io::Error::other("agy not found"))?;
    let out = Command::new(exe).args(["usage", "--json"]).output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!("agy usage exited {}", out.status)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(io::Error::other)?;
    let groups = v
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
        .ok_or_else(|| io::Error::other("agy usage: no command.data.groups"))?;

    let mut buckets: std::collections::HashMap<String, &Value> = std::collections::HashMap::new();
    for g in groups {
        for b in g.get("buckets").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = b.get("id").and_then(Value::as_str) {
                buckets.insert(id.to_string(), b);
            }
        }
    }
    let w = |id: &str| -> Value {
        let empty = Value::Null;
        let b = buckets.get(id).copied().unwrap_or(&empty);
        let used = num(b, "remaining_fraction").map(|f| (1.0 - f) * 100.0);
        window(used, b.get("reset_time").and_then(Value::as_str).and_then(iso_to_epoch))
    };
    let now = now_secs();
    Ok((
        json!({"updated_at": now, "five_hour": w("gemini-5h"), "weekly": w("gemini-weekly")}),
        json!({"updated_at": now, "five_hour": w("3p-5h"), "weekly": w("3p-weekly")}),
    ))
}
