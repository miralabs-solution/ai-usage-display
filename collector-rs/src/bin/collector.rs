//! AI usage collector.
//!
//! GET /usage.json   -> {"generated_at": epoch, "providers": [...]}
//! GET /refresh      -> {"started": bool} — ask for a Claude probe (see probe.rs). The
//!                      display's refresh button calls this when it is on WiFi; over USB
//!                      it sends "@R" up the serial port instead.
//!
//! Advertised on the LAN as mDNS service _ai-usage._tcp (macOS dns-sd), so the display
//! finds this Mac without a configured address. Also pushed over USB serial.
//!
//! Serves on the LAN without auth, like the Python version: the body holds quota
//! percentages, reset times and this Mac's load — no tokens and nothing identifying.

use ai_usage_collector::collector::Collector;
use ai_usage_collector::probe;
use ai_usage_collector::providers::{fix_path, which};
use ai_usage_collector::usb::usb_loop;
use ai_usage_collector::util::logln;
use serde_json::Value;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

struct Args {
    host: String,
    port: u16,
    interval: u64,
    agy_3p: bool,
    once: bool,
    usb_every: f64,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".into(),
            port: 8765,
            interval: 60,
            agy_3p: false,
            once: false,
            usb_every: 5.0,
        }
    }
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let next = |i: usize| -> Result<String, String> {
            argv.get(i + 1).cloned().ok_or_else(|| format!("{} needs a value", argv[i]))
        };
        match argv[i].as_str() {
            "--host" => { a.host = next(i)?; i += 2 }
            "--port" => { a.port = next(i)?.parse().map_err(|_| "--port must be a number".to_string())?; i += 2 }
            "--interval" => { a.interval = next(i)?.parse().map_err(|_| "--interval must be a number".to_string())?; i += 2 }
            "--usb-every" => { a.usb_every = next(i)?.parse().map_err(|_| "--usb-every must be a number".to_string())?; i += 2 }
            "--agy-3p" => { a.agy_3p = true; i += 1 }
            "--once" => { a.once = true; i += 1 }
            "-h" | "--help" => {
                logln("usage: collector [--host H] [--port N] [--interval S] [--agy-3p] [--once] [--usb-every S]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

/// Announce _ai-usage._tcp via macOS dns-sd for as long as this process lives.
fn advertise(port: u16) -> Option<std::process::Child> {
    let exe = which("dns-sd").unwrap_or_else(|| "/usr/bin/dns-sd".into());
    if !exe.exists() {
        logln("dns-sd not found: display needs COLLECTOR_HOST set instead");
        return None;
    }
    let child = Command::new(exe)
        .args(["-R", "AI usage collector", "_ai-usage._tcp", "local", &port.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    logln(format!("advertising _ai-usage._tcp on port {port}"));
    Some(child)
}

fn main() {
    fix_path();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("collector: {e}");
            std::process::exit(2);
        }
    };

    let c = Arc::new(Collector::new(args.agy_3p));

    if args.once {
        c.refresh();
        let snap: Value = serde_json::from_slice(&c.snapshot()).unwrap_or(Value::Null);
        logln(serde_json::to_string_pretty(&snap).unwrap_or_default());
        return;
    }

    {
        let c = Arc::clone(&c);
        std::thread::spawn(move || loop {
            c.refresh();
            // Claude has no CLI to ask, so the only way to keep it current while no
            // session is running is to probe for it.
            probe::auto_if_stale();
            std::thread::sleep(Duration::from_secs(args.interval));
        });
    }
    // Held for the life of the process: dropping it would stop the mDNS advert.
    let _advert = advertise(args.port);

    if args.usb_every > 0.0 {
        let c = Arc::clone(&c);
        std::thread::spawn(move || usb_loop(&c, args.usb_every));
    }

    let addr = format!("{}:{}", args.host, args.port);
    let server = match tiny_http::Server::http(&addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("collector: cannot listen on {addr}: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "serving http://{}/usage.json (refresh {}s)",
        addr, args.interval
    );

    let json = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
        .expect("static header");
    for req in server.incoming_requests() {
        let path = req.url().split('?').next().unwrap_or("").to_string();
        let body = match path.as_str() {
            "/usage.json" | "/" => Some(c.snapshot()),
            "/refresh" => Some(format!("{{\"started\":{}}}", probe::request("http")).into_bytes()),
            _ => None,
        };
        // A client dropping mid-request is normal on a weak link; nothing to report.
        let _ = match body {
            Some(b) => req.respond(tiny_http::Response::from_data(b).with_header(json.clone())),
            None => req.respond(tiny_http::Response::empty(404)),
        };
    }
}
