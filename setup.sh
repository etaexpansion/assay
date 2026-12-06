#!/bin/sh
# Installs the pinned Rust toolchains into this repository on macOS or Linux.
# `env.sh` beside it sets the environment that uses them.
set -eu
cd "$(dirname "$0")"
. ./env.sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --no-modify-path --default-toolchain none
"$CARGO_HOME/bin/rustup" toolchain install 1.100.1 \
    --component clippy --component llvm-tools --component rustfmt
"$CARGO_HOME/bin/rustup" default 1.100.1
"$CARGO_HOME/bin/rustup" toolchain install nightly-2026-12-04 \
    --profile minimal --component miri --component rust-src
