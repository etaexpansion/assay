#!/bin/sh
# Tiny script for Mac OS that installs the Rust toolchain
export RUSTUP_HOME="$PWD/.rustup"
export CARGO_HOME="$PWD/.cargo"
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path
"$CARGO_HOME/bin/rustup" component add llvm-tools
"$CARGO_HOME/bin/rustup" toolchain install nightly-2026-12-04 --profile minimal --component miri --component rust-src
