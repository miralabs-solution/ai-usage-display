# collector-rs

The Mac side of the AI usage display, in Rust. The firmware is C++ and lives in `../firmware`.

| Binary | Installed as | What it does |
|---|---|---|
| `ai-usage` | `~/.local/bin/ai-usage` | The CLI: install, doctor, status, flash, logs, uninstall |
| `collector` | `~/.local/bin/ai-usage-collector` | Reads the three providers, serves `/usage.json`, pushes `@U` lines over USB, advertises `_ai-usage._tcp` |
| `claude-statusline` | `~/.local/bin/claude-statusline` | Claude Code `statusLine` command; writes only the rate limits to `~/.cache/ai-usage/claude-rate-limits.json` |

## Build and install

```bash
cd collector-rs
cargo build --release
cargo test --release
```

`../install.sh` builds this and hands over to `ai-usage install`, which wires up launchd. `cargo` may not be on `PATH`; rustup's shims
are often in `/opt/homebrew/opt/rustup/bin`.

## Layout

| File | What |
|---|---|
| `src/providers.rs` | Claude / Codex / agy quota readers, each with its fallback |
| `src/collector.rs` | Aggregates them into the `/usage.json` document |
| `src/usb.rs` | The serial link to the display (termios, DTR/RTS released so it cannot reset the board) |
| `src/bin/collector.rs` | Arguments, threads, HTTP server, mDNS advert |
| `src/bin/claude-statusline.rs` | The status-line command |
| `src/bin/ai-usage.rs` | The CLI; the only part that writes outside the repo |
| `src/util.rs` | Small shared helpers |

## Behaviour worth knowing

- **One provider failing never blocks the others.** Each reader's error is folded into that
  provider's entry (`"ok": false`) instead of being raised.
- **Claude is read on every request**, not only on the refresh tick: it is a small file read, so
  the number on the display is as fresh as the file. Codex and agy run a CLI, so they come from
  the last refresh (60 s by default).
- **The collector holds the serial port open.** `firmware/scripts/usb_pause.py` makes it let go
  during a firmware upload by creating `~/.cache/ai-usage/usb-pause`; a pause file older than
  two minutes is ignored, so a failed upload cannot wedge it.
- **No API keys anywhere.** Each CLI handles its own auth; the collector only reads what they
  already keep on disk or answer over their own local interface.

## Useful commands

```bash
./target/release/collector --once        # print one snapshot and exit
curl -s localhost:8765/usage.json | jq   # what the display is being served
tail -f /tmp/ai-usage-collector.log      # service log
tail -f ~/.cache/ai-usage/board.log      # what the board prints back over USB
```
