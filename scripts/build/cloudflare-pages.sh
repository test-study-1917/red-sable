#!/usr/bin/env bash
set -euo pipefail

curl --fail --silent --show-error --location https://mise.run | sh
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

unset MISE_ENV
export MISE_CONFIG_FILE="$PWD/.mise/config.toml"
export MISE_GLOBAL_CONFIG_FILE="$MISE_CONFIG_FILE"
export MISE_OVERRIDE_CONFIG_FILENAMES='.mise/config.toml'
export MISE_OVERRIDE_TOOL_VERSIONS_FILENAMES='.pages-tool-versions'

mise trust "$PWD/.mise/config.toml"
mise install

# Cloudflare's build user cannot use sudo. Install clang through mise instead;
# ring needs it to compile its C/assembly support for wasm32.
MISE_CLANG='clang@18.1.8'
mise exec "$MISE_CLANG" -- true

mise exec -- pnpm install --frozen-lockfile

export CARGO_BUILD_JOBS=2
export SABLE_FOSS=1
mise exec "$MISE_CLANG" -- pnpm build

rm -f dist/404.html
