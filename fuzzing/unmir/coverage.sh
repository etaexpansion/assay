#!/bin/sh
set -eu

cd "$(dirname "$0")"
root=$PWD
tools="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin"
if [ ! -x "$tools/llvm-cov" ]; then
    echo "coverage.sh: llvm-cov not found; run \`rustup component add llvm-tools\`" >&2
    exit 2
fi

output=$root/target/coverage
rm -rf "$output"
mkdir -p "$output"
export CARGO_TARGET_DIR="$output/build"
export RUSTFLAGS="-C instrument-coverage"
export LLVM_PROFILE_FILE="$output/profiles/%p-%m.profraw"

objects=$(cargo test --no-run --message-format=json 2>/dev/null \
    | grep -o '"executable":"[^"]*"' \
    | cut -d'"' -f4 \
    | sed 's/^/--object=/')
cargo test

"$tools/llvm-profdata" merge -sparse "$output"/profiles/*.profraw -o "$output/unmir.profdata"
set -- --instr-profile="$output/unmir.profdata" $objects
"$tools/llvm-cov" show "$@" --show-line-counts-or-regions --sources "$root/src" > "$output/annotated.txt"
"$tools/llvm-cov" report "$@" --sources "$root/src" | tee "$output/report.txt"
awk '$1 == "TOTAL" && $3 == 0 && $6 == 0 && $9 == 0 { complete = 1 } END { exit !complete }' "$output/report.txt" || {
    echo "coverage.sh: coverage is below 100%; see $output/annotated.txt" >&2
    exit 1
}
echo "coverage.sh: every region, function and line of src/ is covered"
