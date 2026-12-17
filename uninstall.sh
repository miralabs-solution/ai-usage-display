#!/usr/bin/env bash
# Thin wrapper: the real work is `ai-usage uninstall`.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
if [ -x ./collector-rs/target/release/ai-usage ]; then
  exec ./collector-rs/target/release/ai-usage uninstall "$@"
elif command -v ai-usage >/dev/null 2>&1; then
  exec ai-usage uninstall "$@"
else
  echo "Build it first: ./install.sh — or remove by hand:" >&2
  echo "  launchctl unload ~/Library/LaunchAgents/com.miralabs.ai-usage.plist" >&2
  echo "  rm -f ~/Library/LaunchAgents/com.miralabs.ai-usage.plist" >&2
  echo "  rm -f ~/.local/bin/{ai-usage-collector,claude-statusline,ai-usage}" >&2
  echo "  rm -rf ~/.cache/ai-usage" >&2
  exit 1
fi
