# Keeps everything a build, a test, or an `assay` run reads and writes inside
# this checkout: the toolchains, the cargo registry, Assay's cache, Miri's
# standard library, and temporary files. Source it from the repository root:
# `. ./env.sh`.
if [ ! -f "$PWD/rust-toolchain.toml" ] || [ ! -d "$PWD/harness" ]; then
    echo "env.sh: source this from the root of the repository" >&2
    return 1
fi
export RUSTUP_HOME="$PWD/.rustup"
export CARGO_HOME="$PWD/.cargo"
export ASSAY_CACHE_DIR="$PWD/.assay/cache"
export ASSAY_WORK_DIR="$PWD/.assay"
export MIRI_SYSROOT="$PWD/.assay/cache/miri/nightly-2026-12-04"
export GH_CONFIG_DIR="${GH_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/gh}"
export XDG_CACHE_HOME="$PWD/.assay/xdg/cache"
export XDG_CONFIG_HOME="$PWD/.assay/xdg/config"
export XDG_DATA_HOME="$PWD/.assay/xdg/data"
export XDG_STATE_HOME="$PWD/.assay/xdg/state"
export TMPDIR="$PWD/.assay/tmp"
mkdir -p "$TMPDIR" "$ASSAY_CACHE_DIR"
case ":$PATH:" in
    *":$CARGO_HOME/bin:"*) ;;
    *) export PATH="$CARGO_HOME/bin:$PATH" ;;
esac
