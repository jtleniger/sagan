#!/usr/bin/env sh
#
# Run the style, clippy, and test checks the way CI used to. Each step is also a
# Cargo alias in `.cargo/config.toml` so it can be run on its own.
set -eu

cd "$(dirname "$0")/.."

cargo style
cargo lint
cargo test-all
