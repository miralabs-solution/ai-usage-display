# Design notes — AI usage display (CYD ESP32-2432S028)

How the thing is put together and why. For installing and using it, see the [README](../README.md).

Goal: a CYD screen showing **5-hour and weekly quota %** + reset time for Claude Code, Codex
and Antigravity (agy, Gemini group), plus current date/time (Asia/Bangkok).

## Data sources (verified on macOS)

- **Claude Code (live)**: `claude-statusline` (from `collector-rs/`) is the Claude Code `statusLine` command
  (set in `~/.claude/settings.json`). On each status refresh it
  writes only `rate_limits` to `~/.cache/ai-usage/claude-rate-limits.json`. Collector uses whichever
  Claude source is newer.
- **Claude Code (fallback)**: `~/.claude.json` → `cachedUsageUtilization.utilization.{five_hour,seven_day}`
  (`utilization`, `resets_at` ISO UTC) + `fetchedAtMs`. Only updates while Claude Code runs.
  Read only the % and reset fields (the key also holds `accountUuid`).
- **Codex** (checked against codex-cli 0.172.x): `codex app-server` (stdio by default, **no `--stdio` flag**,
  marked experimental). JSON-RPC: `initialize` → `initialized` → `account/rateLimits/read` →
  `result.rateLimits.primary` (300 min) / `secondary` (10080 min), `usedPercent`, `resetsAt`.
  Prints a harmless `multi_agent is deprecated` error on stderr.
  Fallback: last `rate_limits` in `~/.codex/sessions/**/*.jsonl` (stale between uses).
- **agy** (checked against 1.5.3x): `agy usage --json` → `command.data.groups[].buckets[]` with
  `id` (`gemini-5h`, `gemini-weekly`, `3p-5h`, `3p-weekly`), `remaining_fraction`, `reset_time`
  (UTC). Collector converts to used % = (1 − remaining) × 100. `3p-*` shown only with `--agy-3p`.

Rule in collector + firmware: if `resets_at` has passed, show 0% (window refreshed).
Firmware greys a provider whose `updated_at` is older than 30 min.

## UI (design A)

Corners (same Noto Sans 14, colour #7D838C = 5.1:1 on the background): date top-left,
time + WiFi icon top-right (green OK / amber collector unreachable / red WiFi down),
"by MiraLabs" bottom-left, update time bottom-right. Stale data shows "data Xh old" in its card.
Fonts: Noto Sans (OFL) converted with `tools/make_vlw.py` into `firmware/include/fonts/*.h`
(needs Pillow): `python tools/make_vlw.py NotoSans-Bold.ttf 18 NotoSansBold18 firmware/include/fonts/NotoSansBold18.h`.

One screen: a card per provider (5h ring, weekly bar, time to reset); tap a card → detail
(5-hour + weekly rings, reset time); tap anywhere or wait 60 s → back. Logos are simplified marks drawn with TFT
primitives; build with `-DTEXT_ONLY_LOGOS=1` for plain brand-coloured dots instead.
Touch: XPT2046 (CS 33, IRQ 36, MOSI 32, MISO 39, CLK 25), raw→screen mapping `TS_MIN/MAX*`
in `main.cpp`; taps are logged on serial as `touch raw x,y -> x,y`.

## Claude quota from the VS Code extension (claude-wrapper/)

The statusLine script only runs for Claude Code in a terminal; the VS Code extension has
no status line. `claude-wrapper/` is a small Rust program the extension starts Claude Code
through (`claudeCode.claudeProcessWrapper`). It copies stdout through unchanged and keeps
only `rate_limit_event` -> `rate_limit_info.unifiedWindows` (`five_hour` / `seven_day`,
utilization 0-1 and resetsAt), merged into the same `claude-rate-limits.json` with
`"via": "vscode"`. Nothing else from the stream is stored. ~2 MB RAM per session.

- Build: `cd claude-wrapper && cargo build --release`, then
  `cp target/release/claude-usage-wrapper ~/.local/bin/`
- VS Code user settings: `"claudeCode.claudeProcessWrapper": "/Users/<you>/.local/bin/claude-usage-wrapper"`
- Undo: remove that setting and reload VS Code. If Claude in VS Code will not start,
  this is the first thing to remove.
- The event shape is internal to the extension and may change; then the file simply
  stops updating from VS Code and the terminal statusLine still works.

## Data paths: USB first, WiFi as backup

- **USB**: when the display is plugged into the Mac, the collector keeps the serial port open
  and writes `@U {"t":epoch,"d":<usage.json>}` every 5 s (also sets the board clock). The port is
  opened with DTR/RTS released and no HUPCL, so opening or closing it does not reset the board.
  The board's own serial output goes to `~/.cache/ai-usage/board.log` (capped at 1 MB).
  Header shows a green USB plug icon while USB data is fresh (< 20 s).
- **WiFi**: used when USB is quiet for 20 s; polls every 15 s, retries a failed request once,
  icon turns amber only after 3 failed polls in a row. Claude is read fresh on every request.
- **Uploading firmware** while the collector runs: `firmware/scripts/usb_pause.py` (extra_script)
  creates `~/.cache/ai-usage/usb-pause` so the collector releases the port, then removes it.
  A pause file older than 2 min is ignored (failed upload).
- A board a floor away from the router can sit at -63..-72 dBm with heavy ping loss while the
  Mac itself is fine. USB avoids the whole problem, which is why it is the primary path.

## WiFi and collector discovery (no secrets needed)

- **WiFi**: first boot (no network saved) → setup screen; it closes by itself when USB data arrives.
  A saved network that is unreachable no longer opens it (retried in the background). Setup screen with a QR code. Phone joins
  `MiraLabs-Setup` (random 8-digit password shown on screen), the captive page opens
  (else `192.168.4.1`), pick the 2.4 GHz network, enter its password. Saved in NVS, survives reflash.
  First-boot portal times out after 5 min and reboots. **Hold the screen 3 s at any time** to open
  setup again (timing out there keeps the current network).
- **Collector**: the collector advertises `_ai-usage._tcp` with macOS `dns-sd`; firmware finds it via
  `MDNS.queryService` (3 tries; last working address kept in NVS as fallback) and looks again if a
  request fails (Mac got a new IP).
- `secrets.h` is optional: only `COLLECTOR_HOST`/`COLLECTOR_PORT` to pin the collector.

## Setup on a new machine

1. `brew install platformio`
2. `cd firmware && pio run -t upload` (no secrets.h needed), then set up WiFi from a phone
   (or just leave it on USB).
3. Build and install the collector: `./install.sh`.
4. Collector service: `./install.sh` writes the launchd plist from
   `collector/com.miralabs.ai-usage.plist.template` and starts it.
   Check `curl http://localhost:8765/usage.json`.
5. Claude live data: set `statusLine` in `~/.claude/settings.json` to
   `$HOME/.local/bin/claude-statusline`.

## Notes

- `/usage.json` is served on the LAN without auth; it only contains quota % and reset times.
- Code-level notes on the collector: [../collector-rs/README.md](../collector-rs/README.md).
- Collector needs no API keys: each CLI handles its own auth.
