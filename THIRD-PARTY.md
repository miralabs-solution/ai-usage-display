# Third-party licenses

This project is MIT (see [LICENSE](LICENSE)). It builds on the following, each under its own
licence. Check these yourself before shipping hardware built on this code.

## Firmware (`firmware/`)

| Component | Licence |
|---|---|
| [arduino-esp32](https://github.com/espressif/arduino-esp32) core + ESP-IDF | **LGPL-2.1-or-later** (core) with Apache-2.0 parts |
| [TFT_eSPI](https://github.com/Bodmer/TFT_eSPI) | FreeBSD (BSD-2-Clause) |
| [ArduinoJson](https://github.com/bblanchon/ArduinoJson) | MIT |
| [WiFiManager](https://github.com/tzapu/WiFiManager) | MIT |
| [QRCode](https://github.com/ricmoo/QRCode) | MIT |
| [XPT2046_Touchscreen](https://github.com/PaulStoffregen/XPT2046_Touchscreen) | MIT |
| Noto Sans (bundled as `.h` bitmaps in `firmware/include/fonts/`) | SIL Open Font License 1.1 — see [`OFL.txt`](firmware/include/fonts/OFL.txt) |

The Arduino ESP32 core is LGPL. Distributing a device with this firmware is fine, but
recipients must be able to get the source and relink it — publishing this repository and
pointing at it satisfies that in practice.

Noto Sans may be embedded and shipped in a product under the OFL. The font itself may not be
sold on its own, and the OFL text must travel with it (it is in the fonts folder).

## Collector (`collector-rs/`, `claude-wrapper/`)

Rust crates are listed in each `Cargo.toml`; `cargo tree -e no-dev` prints the tree. They are
MIT/Apache-2.0 dual-licensed at the time of writing. Re-check with `cargo deny` if you ship this
commercially.

## Names and logos

"Claude", "Claude Code", "Codex", "Gemini" and "Antigravity" belong to their respective owners.
This project is not affiliated with, endorsed by, or supported by Anthropic, OpenAI or Google.

The overview screen draws simplified marks for each provider. Saying a product "works with
Claude Code" is ordinary descriptive use; putting someone else's logo on hardware you sell is a
different matter. If you sell these boards, consider building with `-DTEXT_ONLY_LOGOS=1` (see
the README) and get your own advice first.
