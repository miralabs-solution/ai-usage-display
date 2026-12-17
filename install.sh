#!/usr/bin/env bash
# Build and install the collector, then run it as a launchd agent.
# macOS only. Nothing here needs sudo, and nothing leaves your machine.
set -euo pipefail

BIN="$HOME/.local/bin"
LABEL="com.miralabs.ai-usage"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }

command -v cargo >/dev/null || {
  # rustup's shims are not always on PATH
  [ -x /opt/homebrew/opt/rustup/bin/cargo ] && export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
}
command -v cargo >/dev/null || { echo "cargo not found. Install Rust: https://rustup.rs"; exit 1; }

say "Building the collector (release)"
cargo build --release --manifest-path "$REPO/collector-rs/Cargo.toml"

say "Installing binaries into $BIN"
mkdir -p "$BIN"
install -m 755 "$REPO/collector-rs/target/release/collector" "$BIN/ai-usage-collector"
install -m 755 "$REPO/collector-rs/target/release/claude-statusline" "$BIN/claude-statusline"

say "Writing $PLIST"
mkdir -p "$(dirname "$PLIST")"
sed "s|__HOME__|$HOME|g" "$REPO/collector/$LABEL.plist.template" > "$PLIST"

say "Starting the service"
launchctl unload "$PLIST" 2>/dev/null || true
launchctl load "$PLIST"
sleep 2
if curl -fsS -m 5 http://localhost:8765/usage.json >/dev/null; then
  say "Collector is up: http://localhost:8765/usage.json"
else
  echo "Collector did not answer yet. Check /tmp/ai-usage-collector.log"
fi

cat <<'EOT'

==> One manual step, for live Claude Code numbers

Add this to ~/.claude/settings.json (back the file up first):

    "statusLine": { "type": "command", "command": "$HOME/.local/bin/claude-statusline" }

It writes only the rate-limit percentages to ~/.cache/ai-usage/claude-rate-limits.json.
Without it the collector falls back to ~/.claude.json, which updates less often.

Optional, for Claude Code inside VS Code (see docs/DESIGN.md):

    cargo build --release --manifest-path claude-wrapper/Cargo.toml
    cp claude-wrapper/target/release/claude-usage-wrapper ~/.local/bin/

and set "claudeCode.claudeProcessWrapper" to that path in VS Code settings.

To remove everything: ./uninstall.sh
EOT
