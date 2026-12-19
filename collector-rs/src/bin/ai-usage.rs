//! `ai-usage` — one command to install, check and remove the AI usage display.
//!
//! Everything it does is reversible and needs no sudo. It touches exactly three places:
//! ~/.local/bin (two binaries), ~/Library/LaunchAgents (one agent), and — only when asked —
//! the "statusLine" entry in ~/.claude/settings.json.

use serde_json::Value;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LABEL: &str = "com.miralabs.ai-usage";
const PORT: u16 = 8765;
const COLLECTOR_LOG: &str = "/tmp/ai-usage-collector.log";

// ------------------------------------------------------------------ plumbing

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").expect("HOME is not set"))
}

fn bin_dir() -> PathBuf {
    home().join(".local/bin")
}

fn plist_path() -> PathBuf {
    home().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

/// The checkout this binary belongs to: walk up from the current directory looking for the
/// plist template, then fall back to where it was compiled.
fn repo_root() -> io::Result<PathBuf> {
    let marker = Path::new("collector").join(format!("{LABEL}.plist.template"));
    let mut dir = std::env::current_dir()?;
    loop {
        if dir.join(&marker).exists() {
            return Ok(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let guess = built.parent().unwrap_or(&built).to_path_buf();
    if guess.join(&marker).exists() {
        return Ok(guess);
    }
    Err(io::Error::other(
        "cannot find the checkout: run this from inside it, or pass --repo <path>",
    ))
}

fn say(msg: impl std::fmt::Display) {
    println!("\x1b[1m==>\x1b[0m {msg}");
}

fn warn(msg: impl std::fmt::Display) {
    println!("    \x1b[33m!\x1b[0m {msg}");
}

fn ok(msg: impl std::fmt::Display) {
    println!("    \x1b[32mok\x1b[0m {msg}");
}

fn bad(msg: impl std::fmt::Display) {
    println!("    \x1b[31mno\x1b[0m {msg}");
}

fn run(cmd: &str, args: &[&str]) -> io::Result<String> {
    let out = Command::new(cmd).args(args).output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(io::Error::other(format!("{cmd} failed: {err}")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Run a command with its output left on the terminal: builds and flashes are slow and the
/// progress is the point.
fn run_live(cmd: &str, args: &[&str], dir: Option<&Path>) -> io::Result<()> {
    let mut c = Command::new(cmd);
    c.args(args).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let status = c.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{cmd} exited with {status}")))
    }
}

fn which(cmd: &str) -> Option<String> {
    run("/usr/bin/which", &[cmd]).ok().filter(|s| !s.is_empty())
}

/// cargo is often installed but not on PATH (rustup shims).
fn cargo() -> Option<String> {
    which("cargo").or_else(|| {
        let shim = "/opt/homebrew/opt/rustup/bin/cargo";
        Path::new(shim).exists().then(|| shim.to_string())
    })
}

fn serial_ports() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/dev") else {
        return Vec::new();
    };
    let mut v: Vec<String> = dir
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            (n.starts_with("cu.usbserial") || n.starts_with("cu.wchusbserial")).then(|| format!("/dev/{n}"))
        })
        .collect();
    v.sort();
    v
}

fn fetch_usage() -> Option<Value> {
    let body = run("/usr/bin/curl", &["-fsS", "-m", "5", &format!("http://localhost:{PORT}/usage.json")]).ok()?;
    serde_json::from_str(&body).ok()
}

fn agent_loaded() -> bool {
    run("/bin/launchctl", &["list"])
        .map(|s| s.lines().any(|l| l.ends_with(LABEL)))
        .unwrap_or(false)
}

fn confirm(question: &str, assume_yes: bool) -> bool {
    if assume_yes {
        return true;
    }
    print!("    {question} [y/N] ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim(), "y" | "Y" | "yes")
}

// ------------------------------------------------------------------ commands

fn cmd_doctor() -> io::Result<i32> {
    let mut problems = 0;

    say("System");
    match run("/usr/bin/sw_vers", &["-productName"]) {
        Ok(name) => ok(format!("{name} {}", run("/usr/bin/sw_vers", &["-productVersion"]).unwrap_or_default())),
        Err(_) => {
            bad("not macOS — the collector uses macOS-only interfaces");
            problems += 1;
        }
    }

    say("Build tools");
    match cargo() {
        Some(p) => ok(format!("cargo at {p}")),
        None => {
            bad("cargo not found — install Rust from https://rustup.rs");
            problems += 1;
        }
    }
    match which("pio") {
        Some(p) => ok(format!("platformio at {p}")),
        None => warn("pio not found — needed only to flash the board (brew install platformio)"),
    }

    say("Provider CLIs");
    let mut any = false;
    for (cmd, label) in [("claude", "Claude Code"), ("codex", "Codex"), ("agy", "Antigravity")] {
        match which(cmd) {
            Some(_) => {
                ok(label);
                any = true;
            }
            None => warn(format!("{label} not installed — that card will show as unavailable")),
        }
    }
    if !any {
        bad("none of the three CLIs is installed; there would be nothing to display");
        problems += 1;
    }

    say("Board");
    match serial_ports().as_slice() {
        [] => warn("no serial device found — plug the board in (a charge-only cable will not show up)"),
        ports => {
            for p in ports {
                ok(p);
            }
        }
    }

    say("Installation");
    for (p, what) in [
        (bin_dir().join("ai-usage-collector"), "collector binary"),
        (bin_dir().join("claude-statusline"), "statusline binary"),
        (plist_path(), "launchd agent"),
    ] {
        if p.exists() {
            ok(format!("{what}: {}", p.display()));
        } else {
            warn(format!("{what} not installed yet"));
        }
    }
    if agent_loaded() {
        ok("agent is loaded");
    } else {
        warn("agent is not loaded");
    }
    match claude_statusline_setting()? {
        Some(c) => ok(format!("Claude statusLine -> {c}")),
        None => warn("no statusLine in ~/.claude/settings.json: Claude data will be less fresh"),
    }

    say("Collector");
    match fetch_usage() {
        Some(v) => {
            ok(format!("http://localhost:{PORT}/usage.json answers"));
            print_providers(&v);
        }
        None => warn("collector is not answering (that is expected before install)"),
    }

    println!();
    if problems == 0 {
        say("No blocking problems found.");
    } else {
        say(format!("{problems} problem(s) would stop the install."));
    }
    Ok(if problems == 0 { 0 } else { 1 })
}

fn claude_settings() -> PathBuf {
    home().join(".claude/settings.json")
}

fn claude_statusline_setting() -> io::Result<Option<String>> {
    let p = claude_settings();
    if !p.exists() {
        return Ok(None);
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&p)?).unwrap_or(Value::Null);
    Ok(v.get("statusLine")
        .and_then(|s| s.get("command"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

fn print_providers(v: &Value) {
    let now = chrono::Utc::now().timestamp();
    let Some(ps) = v.get("providers").and_then(Value::as_array) else {
        return;
    };
    for p in ps {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("?");
        if !p.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            let why = p.get("error").and_then(Value::as_str).unwrap_or("unavailable");
            println!("      {name:<8} unavailable — {why}");
            continue;
        }
        let pct = |k: &str| {
            p.get(k)
                .and_then(|w| w.get("used"))
                .and_then(Value::as_i64)
                .map(|n| format!("{n}%"))
                .unwrap_or_else(|| "--".into())
        };
        let age = p.get("updated_at").and_then(Value::as_i64).map(|t| now - t).unwrap_or(-1);
        let age = if age < 0 {
            "age unknown".to_string()
        } else if age < 120 {
            format!("{age}s ago")
        } else {
            format!("{}m ago", age / 60)
        };
        println!("      {name:<8} 5h {:<5} week {:<5} {age}", pct("five_hour"), pct("weekly"));
    }
}

fn cmd_install(yes: bool, flash: bool, text_only_logos: bool) -> io::Result<i32> {
    let repo = repo_root()?;
    let Some(cargo) = cargo() else {
        bad("cargo not found — install Rust from https://rustup.rs");
        return Ok(1);
    };

    say("Building the collector");
    run_live(&cargo, &["build", "--release", "--manifest-path", &repo.join("collector-rs/Cargo.toml").to_string_lossy()], None)?;

    say(format!("Installing binaries into {}", bin_dir().display()));
    std::fs::create_dir_all(bin_dir())?;
    let rel = repo.join("collector-rs/target/release");
    for (from, to) in [("collector", "ai-usage-collector"), ("claude-statusline", "claude-statusline"), ("ai-usage", "ai-usage")] {
        let src = rel.join(from);
        if !src.exists() {
            continue;
        }
        let dst = bin_dir().join(to);
        let _ = std::fs::remove_file(&dst); // replace, never write into a running binary
        std::fs::copy(&src, &dst)?;
        ok(dst.display());
    }

    say("Writing the launchd agent");
    let template = std::fs::read_to_string(repo.join("collector").join(format!("{LABEL}.plist.template")))?;
    let plist = template.replace("__HOME__", &home().to_string_lossy());
    std::fs::create_dir_all(plist_path().parent().unwrap())?;
    std::fs::write(plist_path(), plist)?;
    ok(plist_path().display());

    say("Starting the service");
    let p = plist_path().to_string_lossy().to_string();
    let _ = run("/bin/launchctl", &["unload", &p]);
    run("/bin/launchctl", &["load", &p])?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    match fetch_usage() {
        Some(v) => {
            ok("collector is answering");
            print_providers(&v);
        }
        None => {
            bad(format!("collector did not answer; see {COLLECTOR_LOG}"));
            return Ok(1);
        }
    }

    say("Live Claude Code numbers");
    match claude_statusline_setting()? {
        Some(c) if c.contains("claude-statusline") => ok("statusLine is already set"),
        other => {
            if other.is_some() {
                warn("another statusLine command is set; leaving it alone");
            } else {
                println!("    This writes only the rate-limit percentages to ~/.cache/ai-usage/,");
                println!("    by adding a statusLine entry to {}.", claude_settings().display());
                if confirm("Add it? A backup is written first.", yes) {
                    set_claude_statusline()?;
                } else {
                    warn("skipped — Claude data will come from ~/.claude.json and update less often");
                }
            }
        }
    }

    if flash {
        cmd_flash(text_only_logos)?;
    } else {
        say("Next: flash the board");
        println!("    ai-usage flash");
    }
    Ok(0)
}

fn set_claude_statusline() -> io::Result<()> {
    let p = claude_settings();
    let mut v: Value = if p.exists() {
        let backup = p.with_extension("json.backup-ai-usage");
        std::fs::copy(&p, &backup)?;
        ok(format!("backup: {}", backup.display()));
        serde_json::from_str(&std::fs::read_to_string(&p)?).unwrap_or_else(|_| Value::Object(Default::default()))
    } else {
        std::fs::create_dir_all(p.parent().unwrap())?;
        Value::Object(Default::default())
    };
    let cmd = bin_dir().join("claude-statusline").to_string_lossy().to_string();
    v["statusLine"] = serde_json::json!({"type": "command", "command": cmd});
    std::fs::write(&p, serde_json::to_string_pretty(&v)? + "\n")?;
    ok(format!("statusLine -> {cmd}"));
    Ok(())
}

/// Remove only the entry `install` added, leaving the rest of the settings untouched.
fn clear_claude_statusline() -> io::Result<()> {
    let p = claude_settings();
    let backup = p.with_extension("json.backup-ai-usage");
    std::fs::copy(&p, &backup)?;
    ok(format!("backup: {}", backup.display()));
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&p)?)?;
    if let Some(o) = v.as_object_mut() {
        o.remove("statusLine");
    }
    std::fs::write(&p, serde_json::to_string_pretty(&v)? + "\n")?;
    ok("statusLine removed");
    Ok(())
}

fn cmd_flash(text_only_logos: bool) -> io::Result<i32> {
    let repo = repo_root()?;
    if which("pio").is_none() {
        bad("pio not found — brew install platformio");
        return Ok(1);
    }
    match serial_ports().as_slice() {
        [] => {
            bad("no serial device found — plug the board in (a charge-only cable will not work)");
            return Ok(1);
        }
        ports => {
            say("Flashing the board");
            for p in ports {
                println!("    port: {p}");
            }
        }
    }
    if text_only_logos {
        std::env::set_var("PLATFORMIO_BUILD_FLAGS", "-DTEXT_ONLY_LOGOS=1");
        ok("building with -DTEXT_ONLY_LOGOS=1 (plain dots instead of provider marks)");
    }
    run_live("pio", &["run", "-t", "upload"], Some(&repo.join("firmware")))?;
    say("Flashed. The screen should show your cards within a few seconds.");
    Ok(0)
}

/// Wipe the board, NVS included: reflashing keeps NVS, so the WiFi name and password entered
/// during setup would travel with a board you hand on.
fn cmd_erase(yes: bool) -> io::Result<i32> {
    let repo = repo_root()?;
    if which("pio").is_none() {
        bad("pio not found — brew install platformio");
        return Ok(1);
    }
    match serial_ports().as_slice() {
        [] => {
            bad("no serial device found — plug the board in");
            return Ok(1);
        }
        ports => {
            for p in ports {
                println!("    port: {p}");
            }
        }
    }
    warn("this erases the firmware AND the saved WiFi credentials; the screen goes dark");
    if !confirm("Erase the board?", yes) {
        say("Nothing erased.");
        return Ok(0);
    }
    run_live("pio", &["run", "-t", "erase"], Some(&repo.join("firmware")))?;
    say("Board erased. Nothing of yours is left on it; `ai-usage flash` puts the firmware back.");
    Ok(0)
}

fn cmd_status() -> io::Result<i32> {
    if agent_loaded() {
        ok("launchd agent is loaded");
    } else {
        bad("launchd agent is not loaded — try: ai-usage install");
    }
    match fetch_usage() {
        Some(v) => {
            let age = chrono::Utc::now().timestamp() - v.get("generated_at").and_then(Value::as_i64).unwrap_or(0);
            ok(format!("collector answering, data {age}s old"));
            print_providers(&v);
        }
        None => {
            bad("collector is not answering on localhost:8765");
            return Ok(1);
        }
    }
    let board = home().join(".cache/ai-usage/board.log");
    if board.exists() {
        ok(format!("board log: {}", board.display()));
    } else {
        warn("no board log yet — the board writes one once it is flashed and plugged in");
    }
    match serial_ports().as_slice() {
        [] => warn("no board plugged in; the display would be on WiFi only"),
        ports => ok(format!("board at {}", ports.join(", "))),
    }
    Ok(0)
}

/// The refresh button on the display, without the display. The collector decides whether
/// to act: probes are rate limited, so this is cheap to call and may answer "not now".
fn cmd_refresh() -> io::Result<i32> {
    let Ok(body) = run(
        "/usr/bin/curl",
        &["-fsS", "-m", "10", &format!("http://localhost:{PORT}/refresh")],
    ) else {
        bad("collector is not answering on localhost:8765");
        return Ok(1);
    };
    if body.contains("true") {
        ok("probe started — the number lands in a few seconds");
    } else {
        warn("not now: a probe just ran, or one is still running (one a minute)");
    }
    Ok(0)
}

fn cmd_uninstall(yes: bool) -> io::Result<i32> {
    if !confirm("Remove the agent, the binaries, ~/.cache/ai-usage and the collector log?", yes) {
        say("Nothing removed.");
        return Ok(0);
    }
    let p = plist_path().to_string_lossy().to_string();
    let _ = run("/bin/launchctl", &["unload", &p]);
    for f in [
        plist_path(),
        bin_dir().join("ai-usage-collector"),
        bin_dir().join("claude-statusline"),
    ] {
        if f.exists() {
            std::fs::remove_file(&f)?;
            ok(format!("removed {}", f.display()));
        }
    }
    // install never places this one: it is set up by hand, and VS Code is pointed at it by
    // hand too. Deleting it would leave that setting aimed at nothing and VS Code unable to
    // start Claude Code, with no hint as to why.
    let wrapper = bin_dir().join("claude-usage-wrapper");
    if wrapper.exists() {
        say(&format!(
            "left {} alone: install did not put it there. Remove it yourself if you also \n   clear claudeCode.claudeProcessWrapper in VS Code.",
            wrapper.display()
        ));
    }
    let cache = home().join(".cache/ai-usage");
    if cache.exists() {
        std::fs::remove_dir_all(&cache)?;
        ok(format!("removed {}", cache.display()));
    }
    // The agent writes this one: StandardOutPath in the plist points at it.
    let log = PathBuf::from(COLLECTOR_LOG);
    if log.exists() {
        std::fs::remove_file(&log)?;
        ok(format!("removed {}", log.display()));
    }
    // Left in place, Claude Code would run a missing command on every refresh.
    if let Some(c) = claude_statusline_setting()? {
        if c.contains("claude-statusline") {
            warn("~/.claude/settings.json still points statusLine at the binary just removed");
            if confirm("Remove that statusLine entry too?", yes) {
                clear_claude_statusline()?;
            } else {
                warn("left in place — Claude Code will fail to run it until you remove it");
            }
        } else {
            ok("left your own statusLine command alone");
        }
    }
    warn("if you used it: remove \"claudeCode.claudeProcessWrapper\" from VS Code settings");
    say("Done. `ai-usage` itself is still in ~/.local/bin; delete it when you no longer want it.");
    Ok(0)
}

fn cmd_logs(board: bool) -> io::Result<i32> {
    let path = if board {
        home().join(".cache/ai-usage/board.log")
    } else {
        PathBuf::from(COLLECTOR_LOG)
    };
    if !path.exists() {
        bad(format!("{} does not exist yet", path.display()));
        return Ok(1);
    }
    run_live("/usr/bin/tail", &["-f", &path.to_string_lossy()], None)?;
    Ok(0)
}

const USAGE: &str = "\
ai-usage — install and manage the AI usage display

USAGE:
    ai-usage <command> [options]

COMMANDS:
    doctor        Check this machine before installing; changes nothing
    install       Build, install and start the collector
    flash         Build and upload the firmware to the board
    erase         Wipe the board, saved WiFi included — do this before giving one away
    status        Is it running, and what is it showing?
    refresh       Ask the collector for a fresh Claude number (same as the button)
    logs          Follow the collector log (--board for the board's own log)
    uninstall     Remove everything it installed

OPTIONS:
    -y, --yes             Do not ask; take the safe default for each question
        --flash           With `install`: flash the board too
        --text-only-logos Build the firmware with plain dots instead of provider marks
        --board           With `logs`: follow the board log instead
    -h, --help            Show this
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let yes = has("-y") || has("--yes");

    if args.is_empty() || has("-h") || has("--help") {
        print!("{USAGE}");
        return;
    }

    let r = match args[0].as_str() {
        "doctor" => cmd_doctor(),
        "install" => cmd_install(yes, has("--flash"), has("--text-only-logos")),
        "flash" => cmd_flash(has("--text-only-logos")),
        "erase" => cmd_erase(yes),
        "status" => cmd_status(),
        "refresh" => cmd_refresh(),
        "logs" => cmd_logs(has("--board")),
        "uninstall" => cmd_uninstall(yes),
        other => {
            eprintln!("ai-usage: unknown command `{other}`\n");
            print!("{USAGE}");
            Ok(2)
        }
    };

    match r {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("ai-usage: {e}");
            std::process::exit(1);
        }
    }
}
