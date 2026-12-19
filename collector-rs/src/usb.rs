//! USB link to the display. The board uses whichever of USB and WiFi is newer, and USB is
//! the one that works when the 2.4 GHz link is poor.
//!
//! The port settings here are the load-bearing part of this file: the board's auto-reset
//! circuit is wired to DTR/RTS, so the port is opened with those released and with HUPCL
//! cleared. Get this wrong and the display reboots every time the collector starts, stops,
//! or reconnects.

use crate::collector::Collector;
use crate::probe;
use crate::providers::home;
use crate::util::logln;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const PORT_PREFIXES: [&str; 3] = ["cu.usbserial-", "cu.wchusbserial", "cu.SLAB_USBtoUART"];

/// The one line the board sends up: the refresh button on the display. Everything else it
/// prints is boot and diagnostic chatter, which only goes to board.log.
const CMD_REFRESH: &[u8] = b"@R";
const MAX_CMD: usize = 64;

pub fn cache_dir() -> PathBuf {
    home().join(".cache/ai-usage")
}
fn pause_file() -> PathBuf {
    cache_dir().join("usb-pause")
}
fn board_log() -> PathBuf {
    cache_dir().join("board.log")
}

fn find_port() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir("/dev")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| PORT_PREFIXES.iter().any(|p| n.starts_with(p)))
        .map(|n| PathBuf::from("/dev").join(n))
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Created by the firmware upload script so the collector lets go of the port. A pause left
/// behind by a failed upload expires after 2 minutes.
fn usb_paused() -> bool {
    let Ok(m) = fs::metadata(pause_file()) else { return false };
    let Ok(t) = m.modified() else { return false };
    SystemTime::now()
        .duration_since(t)
        .map(|d| d < Duration::from_secs(120))
        .unwrap_or(true)
}

fn open_serial(path: &Path) -> io::Result<OwnedFd> {
    let c = std::ffi::CString::new(path.as_os_str().to_string_lossy().as_bytes())?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };

    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd.as_raw_fd(), &mut t) != 0 {
            return Err(io::Error::last_os_error());
        }
        // Raw mode, and no HUPCL: closing the port must not reset the board.
        t.c_iflag = 0;
        t.c_oflag = 0;
        t.c_lflag = 0;
        t.c_cflag = (libc::CS8 | libc::CREAD | libc::CLOCAL) as libc::tcflag_t;
        t.c_cc[libc::VMIN] = 0;
        t.c_cc[libc::VTIME] = 0;
        libc::cfsetispeed(&mut t, libc::B115200);
        libc::cfsetospeed(&mut t, libc::B115200);
        if libc::tcsetattr(fd.as_raw_fd(), libc::TCSANOW, &t) != 0 {
            return Err(io::Error::last_os_error());
        }
        // Keep DTR/RTS released so the board's auto-reset circuit stays idle.
        let bits: libc::c_int = libc::TIOCM_DTR | libc::TIOCM_RTS;
        if libc::ioctl(fd.as_raw_fd(), libc::TIOCMBIC, &bits) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(fd)
}

fn raw_read(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
    let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn raw_write(fd: &OwnedFd, buf: &[u8]) -> io::Result<usize> {
    let n = unsafe { libc::write(fd.as_raw_fd(), buf.as_ptr() as *const libc::c_void, buf.len()) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn would_block(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

/// Keep the display's USB serial port open; push a snapshot every `every` seconds.
pub fn usb_loop(c: &Collector, every: f64) {
    let _ = fs::create_dir_all(cache_dir());
    let mut log: Option<File> = OpenOptions::new().create(true).append(true).open(board_log()).ok();

    let mut fd: Option<OwnedFd> = None;
    let mut path: Option<PathBuf> = None;
    let (mut last_send, mut opened_at) = (0.0f64, 0.0f64);
    // Rest of a line the port could not take at once (its buffer is ~1 KB).
    let mut pending: Vec<u8> = Vec::new();
    // Rest of a line coming *up* from the board, reassembled across reads.
    let mut rx: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];

    loop {
        let step = (|| -> io::Result<()> {
            if fd.is_some() && usb_paused() {
                fd = None;
                logln("usb: paused for firmware upload");
            }
            if fd.is_none() && !usb_paused() {
                rx.clear();
                if let Some(p) = find_port() {
                    fd = Some(open_serial(&p)?);
                    logln(format!("usb: connected {}", p.display()));
                    path = Some(p);
                    opened_at = crate::util::now_f64();
                    last_send = 0.0;
                    pending.clear();
                }
            }
            let Some(h) = fd.as_ref() else { return Ok(()) };

            match raw_read(h, &mut buf) {
                Ok(0) => {}
                Ok(n) => {
                    if let Some(f) = log.as_mut() {
                        // Keep the board log small.
                        if f.stream_position().unwrap_or(0) > 1_000_000 {
                            let _ = f.set_len(0);
                            let _ = f.seek(SeekFrom::Start(0));
                        }
                        let _ = f.write_all(&buf[..n]);
                    }
                    for &b in &buf[..n] {
                        if b == b'\n' || b == b'\r' {
                            if rx.starts_with(CMD_REFRESH) {
                                probe::request("display button");
                            }
                            rx.clear();
                        } else if rx.len() < MAX_CMD {
                            rx.push(b);
                        }
                    }
                }
                Err(e) if would_block(&e) => {}
                Err(e) => return Err(e),
            }

            let now = crate::util::now_f64();
            // A probe just landed: push it now rather than at the next tick, so the
            // button on the display feels like it did something.
            if probe::take_fresh() {
                last_send = 0.0;
            }
            if pending.is_empty() && now - opened_at > 2.0 && now - last_send >= every {
                let mut line = format!("@U {{\"t\":{},\"d\":", now as i64).into_bytes();
                line.extend_from_slice(&c.snapshot());
                line.extend_from_slice(b"}\n");
                pending = line;
                last_send = now;
            }
            if !pending.is_empty() {
                // Write what fits now, the rest on the next pass: a short write must not
                // split a line across two sends, or the board sees half a document.
                match raw_write(h, &pending) {
                    Ok(n) => pending.drain(..n).for_each(drop),
                    Err(e) if would_block(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();

        if step.is_err() {
            // Unplugged.
            if fd.take().is_some() {
                if let Some(p) = &path {
                    logln(format!("usb: disconnected {}", p.display()));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
