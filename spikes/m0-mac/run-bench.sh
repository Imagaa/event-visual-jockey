#!/bin/sh
# The M0 Mac bench matrix: every scenario with --upload write and --upload staging, 3 rounds,
# alternating (as the M5 A/B on Windows). Waits for other builds (rustc) to finish before each run
# so a busy machine does not end up in the numbers. Reports go to $OUT.
#   BIN=.../evj-m0-mac MEDIA=~/.cache/evj-m0-media OUT=~/.cache/evj-m0-bench SECS=15 ./run-bench.sh
BIN=${BIN:-${CARGO_TARGET_DIR:-target}/release/evj-m0-mac}
M=${MEDIA:-$HOME/.cache/evj-m0-media}
OUT=${OUT:-$HOME/.cache/evj-m0-bench}
SECS=${SECS:-15}
ROUNDS=${ROUNDS:-3}
mkdir -p "$OUT"

quiet() {
    while pgrep -q -x cargo || pgrep -q rustc; do
        echo "waiting: another build is running ($(date +%T))"
        sleep 30
    done
}

run() {
    name=$1
    shift
    for round in $(seq 1 "$ROUNDS"); do
        for up in write staging; do
            f="$OUT/$name-$up-$round"
            # A build that starts during a run spoils it: run it again.
            while :; do
                quiet
                echo "$(date +%T) $name $up round $round ($(uptime | sed 's/.*load/load/'))"
                uptime > "$f.load"
                "$BIN" bench "$SECS" "$@" --upload "$up" --report "$f.txt" > /dev/null 2> "$f.err" || echo "  FAILED: see $f.err"
                pgrep -q -x cargo || pgrep -q rustc || break
                echo "  a build started during the run: repeating it"
            done
            sleep 2
        done
    done
}

if [ -n "$SCENARIO" ]; then
    # One extra scenario: SCENARIO=name ./run-bench.sh <bench args>
    run "$SCENARIO" "$@"
    echo "$(date +%T) done"
    exit 0
fi
run hap4 "$M/bench_hap1.mov" "$M/bench_hapq.mov" "$M/bench_hap5.mov" "$M/bench_hap1b.mov"
run h264x2 "$M/bench_h264.mp4" "$M/bench_h264.mp4"
run hap_h264 "$M/bench_hap1.mov" "$M/bench_h264.mp4"
run hap2_h264-30 "$M/bench_hap1.mov" "$M/bench_hapq.mov" "$M/bench_h264_30.mp4"
run hap4_out2 "$M/bench_hap1.mov" "$M/bench_hapq.mov" "$M/bench_hap5.mov" "$M/bench_hap1b.mov" --outputs 2
echo "$(date +%T) done"
