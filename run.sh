#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# In a release archive the program lies next to this file.
if [ ! -f "$DIR/Cargo.toml" ]; then
    exec "$DIR/media-to-mp3" "$@"
fi

# In the source folder: build what has changed (nothing to do takes no time), then run it.
cargo build --release --manifest-path "$DIR/Cargo.toml"
exec "$DIR/target/release/media-to-mp3" "$@"
