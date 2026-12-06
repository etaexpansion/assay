#!/bin/sh
# Runs the tests with coverage instrumentation and fails unless every region,
# function and line of the sources is covered. With an argument, covers only
# that crate directory: `./coverage.sh harness` or `./coverage.sh fuzzing/unmir`.
set -eu

cd "$(dirname "$0")"
. ./env.sh
root=$PWD
tools="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin"
if [ ! -x "$tools/llvm-cov" ]; then
    echo "coverage.sh: llvm-cov not found; run \`rustup component add llvm-tools\`" >&2
    exit 2
fi

crates=${1:-"harness fuzzing/unmir"}
sources=""
for crate in $crates; do
    sources="$sources $root/$crate/src"
done

output=$root/target/coverage
mkdir -p "$output/profiles"
find "$output/profiles" -name '*.profraw' -delete
export CARGO_TARGET_DIR="$output/build"
export RUSTFLAGS="-C instrument-coverage"
export LLVM_PROFILE_FILE="$output/profiles/%p-%m.profraw"

objects=""
for crate in $crates; do
    manifest="--manifest-path $root/$crate/Cargo.toml"
    objects="$objects $(cargo test $manifest --no-run --message-format=json 2>/dev/null \
        | grep -o '"executable":"[^"]*"' \
        | cut -d'"' -f4 \
        | sed 's/^/--object=/')"
    cargo test $manifest
done

"$tools/llvm-profdata" merge -sparse "$output"/profiles/*.profraw -o "$output/assay.profdata"
set -- --instr-profile="$output/assay.profdata" $objects
"$tools/llvm-cov" show "$@" --show-line-counts-or-regions --sources $sources > "$output/annotated.txt"
"$tools/llvm-cov" report "$@" --sources $sources | tee "$output/report.txt"
awk '$1 == "TOTAL" && $3 == 0 && $6 == 0 && $9 == 0 { complete = 1 } END { exit !complete }' "$output/report.txt" || {
    echo "coverage.sh: coverage is below 100%; see $output/annotated.txt" >&2
    exit 1
}
echo "coverage.sh: every region, function and line is covered"
