# About

## The problem

If you code with an AI assistant on a subscription, you are spending from a quota you cannot
see. Claude Code, Codex and Antigravity each meter usage in a 5-hour window and a weekly one,
and each shows it differently — buried in a status line, behind a command, or not at all. You
find out you are near the limit at the moment it stops working, usually mid-task.

## What this is

A dedicated screen that sits on your desk and answers one question at a glance: **how much is
left, and when does it come back?** One card per provider, a ring for the 5-hour window, a bar
for the week, and the time until each resets.

It is a physical thing on purpose. A browser tab you have to open is a tab you forget; a screen
beside the keyboard is in the corner of your eye while you work.

## How it works

```
Claude Code ─┐
Codex CLI   ─┼─→  collector (Rust, on your Mac)  ──USB──→  CYD board (ESP32 + 320x240 screen)
agy         ─┘         serves /usage.json  ───WiFi──↗
```

The collector reads what each official CLI already keeps on your own machine: a file Claude Code
writes on every status refresh, a local JSON-RPC call to `codex app-server`, a `agy usage --json`
run. It needs **no API keys** — each CLI handles its own authentication — and it sends nothing
anywhere. The board is fed over the USB cable, so the whole thing works with no network; WiFi is
a convenience for putting the screen somewhere else.

## Design choices worth knowing

- **USB first, WiFi second.** A board one floor from the router loses packets badly. The cable is
  already there for power, so it carries the data and the clock too.
- **A provider that fails never takes the others down.** Each reader's error is folded into that
  provider's card instead of breaking the document.
- **Stale is shown, not hidden.** If a provider has not reported for 30 minutes its card greys
  out and says how old the number is, rather than quietly showing a stale percentage as current.
- **Quota only, nothing personal.** The served document holds percentages and reset times. The
  readers deliberately take only those fields, even where the source file holds more.

## Status

It works and it is in daily use, but it is a personal project built against interfaces that
belong to other people. Treat it as something to tinker with, not as a product with a support
line. Issues and pull requests are welcome.

MIT licensed — see [LICENSE](LICENSE).
