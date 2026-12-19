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

## 2. Run it

Plug the board in first, then:

```sh
./install.sh
```

That is the whole thing. It builds the collector, installs it into `~/.local/bin`, starts it as
a launchd agent, flashes the board, and asks you once before adding a `statusLine` entry to
`~/.claude/settings.json` (it writes a backup first). No `sudo` anywhere.

Add `--yes` to accept every default without being asked, or `--text-only-logos` to build the
firmware with plain coloured dots instead of the provider marks — do that for a board you are
giving away or selling.

If you would rather see what it would touch before running it:

```sh
./install.sh --help   # or, once installed: ai-usage doctor
```

`ai-usage doctor` checks macOS, the build tools, which provider CLIs you have, whether the board
is plugged in and whether anything is installed yet. It changes nothing.

## 3. Done

The screen should show your cards within a few seconds, with a green plug icon in the top right
meaning data is arriving over USB. There is nothing else to set up — **WiFi is optional**.

Check it any time with `ai-usage status`.

If you want the screen somewhere away from the Mac: hold a finger on the screen for 3 seconds,
join `MiraLabs-Setup` from a phone (the password is shown on the screen), and pick your 2.4 GHz
network. The board finds the collector by itself over mDNS.

## Optional: Claude Code inside VS Code

`install` reads Claude's quota through a statusLine command, which Claude Code runs in a
terminal. If you work in the VS Code extension instead, that command may not run, and the
Claude card goes stale between terminal sessions.

`claude-wrapper/` is for that case. It starts Claude Code on the extension's behalf, passes
everything through untouched, and keeps only the quota windows it sees — the same file the
statusLine writes. Set it up by hand:

```sh
cargo build --release --manifest-path claude-wrapper/Cargo.toml
install -m 755 claude-wrapper/target/release/claude-usage-wrapper ~/.local/bin/
```

Then in VS Code settings set `claudeCode.claudeProcessWrapper` to the full path
(`/Users/<you>/.local/bin/claude-usage-wrapper`) and reload the window.

`ai-usage uninstall` leaves this binary where it is, because it did not put it there: deleting
it would leave VS Code pointing at nothing and unable to start Claude Code. To undo it, clear
that setting first, then delete the binary.

## Troubleshooting

**`pio: command not found`** — `brew install platformio`, then open a new terminal.

**Upload fails with "could not open port"** — check the cable carries data. If the board was
just flashed by something else, unplug and replug it.

**The screen is blank or the colours are inverted** — some boards sold as CYD use an ST7789
panel. In `firmware/platformio.ini`, swap `-DILI9341_2_DRIVER=1` for
`-DST7789_DRIVER=1 -DTFT_INVERSION_ON=1` and flash again.

**Nothing on the screen / want to know what is wrong** — `ai-usage status` first, then
`ai-usage doctor`. For the collector's own log, `ai-usage logs`; for what the board prints back,
`ai-usage logs --board`.

**A card says "data N m old"** — that provider has not reported recently. For Claude the
collector normally refreshes this by itself at 25 minutes, and tapping the `updated` time in
the bottom right (or `ai-usage refresh`) asks for it on the spot; if neither helps, check you are
still signed in with `claude`. For Codex or Antigravity, check you are still signed in to that
CLI.

**The footer says `refreshing...` but nothing changes** — `ai-usage logs` says why. A probe needs
the network and a signed-in Claude Code; after one fails the collector waits ten minutes before
trying again.

**Taps land in the wrong place** — touch panels vary. Taps are logged over serial
(`tail -f ~/.cache/ai-usage/board.log`); adjust `TS_MINX / TS_MAXX / TS_MINY / TS_MAXY` in
`firmware/src/main.cpp`.

**Removing it all** — `./uninstall.sh` (or `ai-usage uninstall`). It removes the service, the
binaries and the cache, and offers to take its own `statusLine` entry back out of
`~/.claude/settings.json`, backing the file up first. It never touches anything else in there.
