#!/usr/bin/env bash
# One command to install the AI usage display.
#
#   git clone https://github.com/miralabs-solution/ai-usage-display
#   cd ai-usage-display && ./install.sh
#
# Builds the `ai-usage` tool, then hands over to it. Everything after this is `ai-usage`:
#   ai-usage status | doctor | flash | logs | uninstall
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

if ! command -v cargo >/dev/null 2>&1; then
  # rustup's shims are not always on PATH
  if [ -x /opt/homebrew/opt/rustup/bin/cargo ]; then
    export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
  else
    echo "cargo not found. Install Rust first: https://rustup.rs" >&2
    exit 1
  fi
fi

printf '\033[1m==>\033[0m Building the installer\n'
cargo build --release --quiet --manifest-path collector-rs/Cargo.toml

# --flash unless the caller asked for something else; pass -y to answer every prompt safely.
exec ./collector-rs/target/release/ai-usage install --flash "$@"
