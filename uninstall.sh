#!/usr/bin/env bash
# Undo install.sh. Leaves ~/.claude/settings.json alone: remove "statusLine" yourself.
set -euo pipefail
LABEL="com.miralabs.ai-usage"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"

launchctl unload "$PLIST" 2>/dev/null || true
rm -f "$PLIST"
rm -f "$HOME/.local/bin/ai-usage-collector" "$HOME/.local/bin/claude-statusline"
rm -f "$HOME/.local/bin/claude-usage-wrapper"
rm -rf "$HOME/.cache/ai-usage"
echo "Removed the agent, the binaries and ~/.cache/ai-usage."
echo "Still to do by hand:"
echo "  - remove \"statusLine\" from ~/.claude/settings.json"
echo "  - remove \"claudeCode.claudeProcessWrapper\" from VS Code settings, then reload VS Code"
