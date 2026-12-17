# AI usage display

A small desk screen that shows how much of your AI coding quota is left: the **5-hour** and
**weekly** windows for Claude Code, Codex and Antigravity (Gemini), and how long until each
window resets.

<p align="center">
  <img src="docs/img/screen.svg" alt="The display: one card per provider, each with a 5-hour ring, a weekly bar and the time to reset" width="560">
</p>

It runs on a **CYD** board (ESP32-2432S028R, a 2.8" 320x240 touch screen) plus a small collector
on your Mac. The board plugs into the Mac over USB and **works with no network at all**; WiFi is
an optional extra.

> Unofficial. Not affiliated with, endorsed by or supported by Anthropic, OpenAI or Google.
> It reads what the official CLIs already keep on your own machine. No API keys, and nothing
> leaves your Mac.

## What you need

- A **CYD ESP32-2432S028R** board ("ESP32 Cheap Yellow Display", roughly $10-15)
- A **Mac**. The collector uses macOS-only interfaces, so Linux and Windows are not supported.
- A USB cable, and at least one of Claude Code, Codex CLI or `agy`, signed in

## Install

Plug the board in, then:

```sh
git clone https://github.com/miralabs-solution/ai-usage-display
cd ai-usage-display
./install.sh
```

That is the whole install: it builds the collector, starts it as a background service, flashes
the board and asks once before touching your Claude Code settings. Add `--yes` to answer every
question with its safe default and leave it unattended.

Afterwards the same tool manages it:

```sh
ai-usage status      # is it running, and what is it showing?
ai-usage doctor      # check this machine; changes nothing
ai-usage flash       # re-flash the board
ai-usage erase       # wipe the board, saved WiFi included
ai-usage logs        # follow the collector log (--board for the board's own)
ai-usage uninstall   # remove everything it installed
```

Full walkthrough with troubleshooting: **[INSTALL.md](INSTALL.md)**.
Installing with a coding agent: **[AGENTS.md](AGENTS.md)**.

## Using it

- **USB is the main path.** While the board is plugged in, the collector pushes data and the
  clock down the serial port every 5 seconds. No network needed. A green plug icon in the
  header means USB data is fresh.
- **WiFi is optional.** On first boot the board shows a QR code; join `MiraLabs-Setup` from a
  phone and pick your 2.4 GHz network. Hold the screen for 3 seconds any time to change it.
  If WiFi is out of range the board just keeps using USB.
- **Tap a card** for its detail screen (5-hour and weekly rings, reset times). Tap again, or
  wait a minute, to go back.

## Where the numbers come from

| Provider | Source |
|---|---|
| **Claude Code** | `claude-statusline`, installed as a `statusLine` command, writes the rate limits to `~/.cache/ai-usage/`. Falls back to `~/.claude.json`. For Claude Code inside VS Code there is an optional wrapper, see [docs/DESIGN.md](docs/DESIGN.md) |
| **Codex** | `codex app-server` over JSON-RPC. Falls back to the newest `rate_limits` in `~/.codex/sessions/` |
| **Antigravity** | `agy usage --json` |

You do not need all three. A provider you have not installed shows a quiet `n/a` rather than
an error — nothing is wrong, there is just nothing to show:

<p align="center">
  <img src="docs/img/screen-unavailable.svg" alt="The same display with Antigravity not installed: its card reads n/a in grey" width="560">
</p>

A provider that *is* installed but failed shows `ERR` in amber instead, because that one is
worth looking into. `ai-usage status` prints the reason either way.

Claude only reports its quota **while Claude Code is running**, so that card goes grey and says
"data N m old" after a quiet spell. The number is still correct — it cannot change while nothing
is running. Codex and Antigravity are polled every 60 seconds.

## Security

- **No credentials anywhere.** The project holds no API keys and asks for none. Each provider
  CLI handles its own authentication; the collector only reads what those tools already keep
  on your machine, and takes the quota fields alone — the Claude reader skips the account id
  sitting next to them in the same file.
- **Nothing is sent anywhere.** The collector talks to localhost, your LAN and the USB cable.
  There is no telemetry, no upload, no outbound request of any kind.
- **`/usage.json` has no authentication** and binds to all interfaces so the board can reach it
  over WiFi. It carries quota percentages and reset times, nothing else. If you only ever use
  USB, run the collector with `--host 127.0.0.1` and nothing is exposed at all.
- **A board remembers the WiFi you set up on it.** The credentials live in NVS in the clear and
  survive a reflash, so `ai-usage flash` alone does not remove them. Before you hand a board to
  anyone, run **`ai-usage erase`**, which wipes NVS too.
- The setup access point uses a 12-character random password (~59 bits) from the ESP32 hardware
  RNG, so the short window it is open cannot be brute-forced from the handshake.

## Before you give one to someone else

- `/usage.json` is served on your LAN **with no authentication**. It holds quota percentages
  and reset times, nothing more, but on an untrusted network bind it to localhost and use USB.
- It depends on file formats and process behaviour **internal to the official CLIs**. Those can
  change without warning, and then a provider simply stops updating. Say so to whoever you hand
  it to.
- Build with `-DTEXT_ONLY_LOGOS=1` to replace the provider marks with plain coloured dots.
  See [THIRD-PARTY.md](THIRD-PARTY.md) before selling hardware with this on it.

## More

- [ABOUT.md](ABOUT.md) — what this is and why it exists
- [INSTALL.md](INSTALL.md) — step by step, with troubleshooting
- [AGENTS.md](AGENTS.md) — instructions for a coding agent doing the install
- [docs/DESIGN.md](docs/DESIGN.md) — how it is built: UI, USB protocol, WiFi setup
- [collector-rs/README.md](collector-rs/README.md) — the Mac-side collector
- [THIRD-PARTY.md](THIRD-PARTY.md) — dependency licences, names and logos

MIT — see [LICENSE](LICENSE).
