# AGENTS.md

Instructions for a coding agent installing this project on a user's Mac. Written for Claude
Code, Codex, Cursor and friends. A human should read [INSTALL.md](INSTALL.md) instead.

## What this project is

A desk display showing AI coding quota (Claude Code, Codex, Antigravity). Two parts: a Rust
collector that runs on macOS, and C++ firmware for a CYD ESP32-2432S028R board. They talk over
USB serial, and optionally over the LAN.

## Rules for you

1. **Never put a real WiFi password, token or API key into any file.** None are needed. If the
   user offers one, tell them it is not required.
2. **Do not edit `~/.claude/settings.json` or VS Code settings without asking.** `ai-usage`
   asks before adding its `statusLine` entry and before taking it back out, and writes a backup
   either way. Do not edit that file by hand around it.
3. **Do not run `sudo`.** Nothing here needs it. If something seems to, stop and report.
4. **Do not flash the board without confirming** which serial port is the board. Flashing an
   unknown device is destructive.
5. `firmware/include/secrets.h` is git-ignored and optional. Create it only to pin a collector
   address, never for WiFi credentials.

## Preconditions to check first

```sh
sw_vers -productName                 # must be macOS
command -v cargo || ls /opt/homebrew/opt/rustup/bin/cargo
command -v pio   || echo "brew install platformio"
ls /dev/cu.usbserial-* /dev/cu.wchusbserial* 2>/dev/null   # the board, when plugged in
```

If `cargo` is missing from `PATH` but present under rustup, prepend
`/opt/homebrew/opt/rustup/bin` instead of installing Rust again.

## Steps

### 0. Check the machine first

```sh
./install.sh --help
```

Once anything is built you can also run `ai-usage doctor`, which checks macOS, cargo, pio, the
provider CLIs, the serial port and what is already installed, and changes nothing.

### 1. Install

```sh
./install.sh --yes          # add --text-only-logos for a board that will be given away
```

This builds the collector, installs it, starts the launchd agent, flashes the board and sets the
Claude `statusLine` (backing the settings file up first). `--yes` is what makes it
non-interactive; without it, it stops to ask about the settings file and you cannot answer.

Verify, and do not continue until this returns JSON:

```sh
curl -fsS localhost:8765/usage.json
```

Expected shape:

```json
{"generated_at": 1797484306,
 "providers": [{"name": "CLAUDE", "ok": true,
                "five_hour": {"used": 15, "resets_at": 1797497400, "expired": false},
                "weekly": {"used": 2, "resets_at": 1798059600, "expired": false},
                "updated_at": 1797484306}]}
```

`"ok": false` on a provider means that CLI is missing or signed out. That is not a failure of
the install — report which ones are live and move on.

### 2. Flash the firmware

`install.sh` already does this. Re-flash on its own with:

```sh
ai-usage flash                      # --text-only-logos for a board meant for someone else
```

It refuses to run when no serial device is present, so it cannot flash the wrong thing by
accident. Confirm with the user which port is the board if more than one is listed.

### 3. Live Claude Code numbers (ask first)

Propose adding to `~/.claude/settings.json`, with `$HOME` expanded to the real path:

```json
"statusLine": { "type": "command", "command": "/Users/<user>/.local/bin/claude-statusline" }
```

Back the file up before writing. If the user declines, say that Claude data will come from
`~/.claude.json` instead and update less often. This is a working setup, not a broken one.

Either way the collector also **probes** for the Claude number when it has gone stale, and
when the user taps the `updated` time on the display or runs `ai-usage refresh`. A probe runs
one tiny headless `claude` turn (Haiku, no tools) purely for the rate-limit event it prints.
It is the only outbound request this project makes. Do not raise its rate (one a minute, ten
minutes after a failure) and do not call it on a loop to "test" it: each probe spends a little
of the quota it reports.

## How to verify the whole thing works

The probe's own logic (parsing a `rate_limit_event`, merging the cache file, the rate-limit
gate) has unit tests that never start `claude`:

```sh
cd collector-rs && cargo test
```

```sh
curl -s localhost:8765/usage.json | python3 -c 'import json,sys,time
d=json.load(sys.stdin); now=int(time.time())
for p in d["providers"]:
    print(p["name"], p["ok"], now - p.get("updated_at", 0), "s old")'
tail -5 /tmp/ai-usage-collector.log        # expect "usb: connected ..." when plugged in
tail -5 ~/.cache/ai-usage/board.log        # expect "usb: receiving data" after a flash
```

The board log only grows when the board prints something. Silence there is normal and is **not**
evidence of a problem; `usb: connected` in the collector log plus a fresh `generated_at` is.

## Known failure modes, and what they actually mean

| Symptom | Meaning |
|---|---|
| A provider is `"ok": false` | That CLI is missing or signed out. Expected, not fatal |
| `CLAUDE` is `ok` but `updated_at` is old | Claude Code has not run recently, and no probe has succeeded yet. Try `ai-usage refresh`; if it stays old, `ai-usage logs` gives the reason |
| `ai-usage refresh` says "not now" | A probe ran in the last minute, or one is in flight. Working as intended; wait |
| flashing cannot open the port | Cable is charge-only, or another program holds the port. The collector releases it automatically during upload |
| Board shows the WiFi setup screen | No network saved. It closes by itself once USB data arrives. WiFi is not required |
| Blank screen or inverted colours | Board uses an ST7789 panel. See the flag swap in INSTALL.md |

## Do not

- Do not "fix" the collector being macOS-only by adding Linux paths; it is deliberate.
- Do not add authentication or TLS to `/usage.json` unasked — it is a LAN endpoint by design,
  documented as such in the README.
- Do not commit `firmware/.pio/`, `*/target/`, or `firmware/include/secrets.h`.
