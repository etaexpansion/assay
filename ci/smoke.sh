#!/bin/sh
set -eu

usage="usage: ci/smoke.sh good|broken [good|broken]"
candidate=${1:?$usage}
expected=${2:-$candidate}
cd "$(dirname "$0")/.."
. ./env.sh

assay=${ASSAY:-$PWD/target/release/assay}
work=$PWD/.assay/smoke/$candidate
logs=$work/logs
results=$work/results
config=$work/assay.toml
rm -rf "$work"
mkdir -p "$logs" "$results"
export ASSAY_WORK_DIR="$work"
export ASSAY_CRATES_LOCK="$work/crates.lock.toml"

reference=$(rustup which rustc)
compiler=$reference
if [ "$candidate" = broken ]; then
    mkdir -p "$work/toolchain/bin"
    compiler=$work/toolchain/bin/rustc
    sed "s|@REFERENCE@|$reference|" ci/broken-rustc.sh > "$compiler"
    chmod +x "$compiler"
    echo alloctests > "$work/toolchain/bin/crates"
fi
cat > "$config" <<EOF
[candidate]
path = "$compiler"

[candidate.capabilities]
error-lines = true
custom-mir = true
nightly-features = true

[baseline]
path = "$work/baseline.toml"
EOF

failures=""
status=0

failed() {
    failures="$failures
  $*"
    echo "FAILED: $*"
}

run() {
    label=$1
    shift
    echo "== $label: assay $*"
    status=0
    "$assay" "$@" > "$logs/$label.log" 2>&1 || status=$?
    tail -n 12 "$logs/$label.log" | cut -c1-240
    echo "== $label: exit $status"
}

exits() {
    if [ "$status" != "$2" ]; then
        failed "$1 exited with status $status, and $2 was expected"
    fi
}

row() {
    "$assay" report merge "$1" --config "$config" 2> /dev/null | awk -F'|' -v suite="$2" '
        { name = $2; gsub(/ /, "", name) }
        name == suite { print $3 + 0, $4 + $5 + $6 + 0, $9 + 0 }'
}

judge() {
    label=$1
    directory=$2
    shift 2
    case $expected in
        good) exits "$label" 0 ;;
        broken) exits "$label" 1 ;;
    esac
    for suite in "$@"; do
        counted=$(row "$directory" "$suite")
        read -r pass bad infra <<EOF
${counted:-0 0 0}
EOF
        echo "$label: $suite has $pass passes, $bad failures, $infra harness errors"
        if [ "$pass" -eq 0 ]; then
            failed "$label: nothing in $suite passed"
        fi
        if [ "$infra" -ne 0 ]; then
            failed "$label: $suite had $infra harness errors"
        fi
        if [ "$expected" = good ] && [ "$bad" -ne 0 ]; then
            failed "$label: $suite had $bad failures under a good compiler"
        fi
        if [ "$expected" = broken ] && [ "$bad" -eq 0 ]; then
            failed "$label: $suite had no failures under a broken compiler"
        fi
    done
}

run doctor doctor --config "$config"
exits doctor 0

run basic run basic --tier quick --config "$config" --format json --out "$results/basic"
judge basic "$results/basic" basic

run corpus-build corpus build --seeds 2 \
    --filter ui/drop --filter ui/loops --filter ui/numbers-arithmetic \
    --filter run-make/archive --filter run-make/bare-outfile \
    --filter library/alloctests
exits corpus-build 0
export ASSAY_CORPUS="$work/corpus/$(ls "$work/corpus" | grep -v assets | head -n 1)"

run oracle run oracle fuzz --tier full --budget 45s --config "$config" \
    --format json --out "$results/oracle"
judge oracle "$results/oracle" oracle fuzz
if [ -d "$work/findings" ]; then
    mv "$work/findings" "$work/findings-run"
fi

for shard in 1 2; do
    run "shard-$shard" run oracle --tier full --shard "$shard/2" --config "$config" \
        --format json --out "$results/shards"
done
whole=$(row "$results/oracle" oracle)
shards=$(row "$results/shards" oracle)
echo "shards: the whole run counted $whole, and the two shards $shards"
if [ -z "$whole" ] || [ "$whole" != "$shards" ]; then
    failed "shards: the two shards do not add up to the whole run"
fi

for mode in crash verdict metamorphic; do
    run "fuzz-$mode" fuzz run --mode "$mode" --budget 20s --config "$config"
    saved=$(find "$work/findings" -mindepth 1 -maxdepth 1 -type d 2> /dev/null | sort | head -n 1)
    if [ "$expected" = good ]; then
        exits "fuzz-$mode" 0
        if [ -n "$saved" ]; then
            failed "fuzz-$mode: a good compiler left the finding $saved"
        fi
        continue
    fi
    exits "fuzz-$mode" 1
    if [ -z "$saved" ]; then
        failed "fuzz-$mode: a broken compiler left no finding"
        continue
    fi
    run "replay-$mode" fuzz replay "$saved" --config "$config"
    exits "replay-$mode" 1
    if [ "$mode" = crash ]; then
        run "reduce-$mode" fuzz reduce "$saved" --config "$config"
        exits "reduce-$mode" 0
        reduced=$(tail -n 1 "$logs/reduce-$mode.log")
        if [ ! -s "$reduced" ]; then
            failed "reduce-$mode: no reduced program at $reduced"
        fi
    fi
    mv "$work/findings" "$work/findings-$mode"
done

if [ -z "${SMOKE_OFFLINE:-}" ]; then
    run crates-refresh crates refresh --count 5 --config "$config"
    exits crates-refresh 0
    tested=$(awk -F'"' '$1 ~ /^name/ { name = $2 } $1 ~ /^class/ && $2 == "tested" { print name }' \
        "$ASSAY_CRATES_LOCK")
    first=$(echo "$tested" | head -n 1)
    echo "crates: the lock file tests: $(echo "$tested" | tr '\n' ' ')"
    if [ -z "$first" ]; then
        failed "crates: the lock file tests no crate"
    fi
    if [ "$candidate" = broken ]; then
        echo "$first" | tr '-' '_' >> "$work/toolchain/bin/crates"
    fi

    run crates-fetch crates fetch --config "$config"
    exits crates-fetch 0

    run crates run crates --tier full --config "$config" --format json --out "$results/crates"
    judge crates "$results/crates" crates

    run bench bench run --repeat 1 --filter "$first" --out "$work/bench.json" --config "$config"
    exits bench 0
    run bench-same bench compare "$work/bench.json" "$work/bench.json" --threshold 10
    exits bench-same 0
    if [ "$candidate" = good ]; then
        jq '.measurements[].candidate |= map(. * 3)' "$work/bench.json" > "$work/slower.json"
        run bench-slower bench compare "$work/bench.json" "$work/slower.json" --threshold 50
        exits bench-slower 1
    fi
fi

mkdir -p "$results/all"
for phase in basic oracle crates; do
    if [ -f "$results/$phase/results.jsonl" ]; then
        cp "$results/$phase/results.jsonl" "$results/all/$phase.jsonl"
    fi
done
run report report merge "$results/all" --config "$config" \
    --summary "$work/summary.md" --junit "$work/junit.xml"
judge report "$results/all" basic oracle fuzz
if [ ! -s "$work/summary.md" ] || [ ! -s "$work/junit.xml" ]; then
    failed "report: the summary or the JUnit file is missing"
fi

run baseline baseline update "$results/basic" --config "$config"
exits baseline 0
run ratchet run basic --tier quick --config "$config"
if [ "$candidate" = "$expected" ]; then
    exits ratchet 0
fi

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
        echo "## Smoke run with the $candidate compiler, expected to be $expected"
        echo
        cat "$work/summary.md"
        echo
        if [ -n "$failures" ]; then
            echo '```'
            echo "failed:$failures"
            echo '```'
        fi
    } >> "$GITHUB_STEP_SUMMARY"
fi

if [ -n "$failures" ]; then
    echo "smoke: the $candidate compiler did not behave as a $expected one:$failures"
    exit 1
fi
echo "smoke: the $candidate compiler behaved as a $expected one in every phase"
