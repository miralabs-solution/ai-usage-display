# Installing

About 20 minutes, most of it waiting for things to build. macOS only.

If you would rather have a coding agent do it, hand it [AGENTS.md](AGENTS.md) instead.

## 0. What 

| | |
|---|---|
| Board | CYD **ESP32-2432S028R**, 2.8" 320x240 with resistive touch |
| Cable | USB data cable (a charge-only cable will not work) |
| Mac | Any recent macOS. Apple Silicon and Intel both fine |
| Tools | [Homebrew](https://brew.sh), [Rust](https://rustup.rs), PlatformIO |
| Accounts | At least one of Claude Code, Codex CLI, `agy` — already signed in |

```sh
brew install platformio
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # if you have no Rust
```

## 1. Get the code

```sh
git clone https://github.com/miralabs-solution/ai-usage-display
cd ai-usage-display
```

## 2. Install the collector

```sh
./install.sh
```

This builds two binaries into `~/.local/bin`, writes a launchd agent into
`~/Library/LaunchAgents`, and starts it. It needs no `sudo` and touches nothing else.

Check it:

```sh
curl -s localhost:8765/usage.json
```

You should get JSON with a `providers` array. A provider you are not signed in to shows
`"ok": false` — that is fine, the others still work.

## 3. Turn on live Claude Code numbers

This step is manual on purpose: it edits your own Claude Code settings.

Back up first, then add the `statusLine` entry to `~/.claude/settings.json`:

```sh
cp ~/.claude/settings.json ~/.claude/settings.json.backup
```

```json
{
  "statusLine": { "type": "command", "command": "/Users/YOU/.local/bin/claude-statusline" }
}
```

Use your real home path — launchd and Claude Code do not expand `~` here. The command writes
only the rate-limit percentages to `~/.cache/ai-usage/claude-rate-limits.json` and prints a
normal status line.

Without this step Claude still works, from `~/.claude.json`, but updates less often.

## 4. Flash the board

Plug the board in, then:

```sh
cd firmware
pio run -t upload
```

The first build downloads the ESP32 toolchain and takes a few minutes. The collector lets go of
the serial port by itself during the upload and takes it back afterwards.

To sell or give the board away, build without the provider marks:

```sh
PLATFORMIO_BUILD_FLAGS="-DTEXT_ONLY_LOGOS=1" pio run -t upload
```

## 5. Done

The screen should show your cards within a few seconds, with a green plug icon in the top right
meaning data is arriving over USB. There is nothing else to set up — **WiFi is optional**.

If you want the screen somewhere away from the Mac: hold a finger on the screen for 3 seconds,
join `MiraLabs-Setup` from a phone (the password is shown on the screen), and pick your 2.4 GHz
network. The board finds the collector by itself over mDNS.

## Troubleshooting

**`pio: command not found`** — `brew install platformio`, then open a new terminal.

**Upload fails with "could not open port"** — check the cable carries data. If the board was
just flashed by something else, unplug and replug it.

**The screen is blank or the colours are inverted** — some boards sold as CYD use an ST7789
panel. In `firmware/platformio.ini`, swap `-DILI9341_2_DRIVER=1` for
`-DST7789_DRIVER=1 -DTFT_INVERSION_ON=1` and flash again.

**`curl localhost:8765` refuses the connection** — look at `/tmp/ai-usage-collector.log`. If the
agent did not start: `launchctl load ~/Library/LaunchAgents/com.miralabs.ai-usage.plist`.

**A card says "data N m old"** — that provider has not reported recently. For Claude this is
normal when you have not used it for a while: the quota cannot change while nothing is running.
For Codex or Antigravity, check you are still signed in to that CLI.

**Taps land in the wrong place** — touch panels vary. Taps are logged over serial
(`tail -f ~/.cache/ai-usage/board.log`); adjust `TS_MINX / TS_MAXX / TS_MINY / TS_MAXY` in
`firmware/src/main.cpp`.

**Removing it all** — `./uninstall.sh`, then take `statusLine` back out of
`~/.claude/settings.json`.
