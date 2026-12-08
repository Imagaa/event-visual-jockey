#!/bin/sh
# 1080p bench clips for the M0 Mac spike, written outside the repo, plus the small odd-size HAP
# fixture used by the hap_tex tests. Same sources / HAP arguments as tools/make-bench-media.sh;
# H.264 uses libx264 (h264_mf is Windows-only).
#   FFMPEG=/path/to/ffmpeg OUT=~/.cache/evj-m0-media SECS=20 ./make-media.sh
# ONLY_FIXTURE=1 skips the bench clips (~1.5 GB for 20 s).
set -e
FFMPEG=${FFMPEG:-ffmpeg}
OUT=${OUT:-$HOME/.cache/evj-m0-media}
SECS=${SECS:-20}
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT" "$HERE/fixtures"
ff() { "$FFMPEG" -hide_banner -y -v error "$@"; }
if [ -z "$ONLY_FIXTURE" ]; then
    src="-f lavfi -i testsrc2=size=1920x1080:rate=60 -t $SECS"
    ff $src -c:v hap -format hap "$OUT/bench_hap1.mov"
    ff $src -c:v hap -format hap_q "$OUT/bench_hapq.mov"
    ff -f lavfi -i mandelbrot=size=1920x1080:rate=60 -t "$SECS" -c:v hap -format hap_alpha "$OUT/bench_hap5.mov"
    ff -f lavfi -i life=size=1920x1080:rate=60:mold=10 -t "$SECS" -c:v hap -format hap "$OUT/bench_hap1b.mov"
    ff $src -c:v libx264 -b:v 12M -pix_fmt yuv420p -g 60 "$OUT/bench_h264.mp4"
    ff -f lavfi -i testsrc2=size=1920x1080:rate=30 -t "$SECS" -c:v libx264 -b:v 12M -pix_fmt yuv420p -g 60 "$OUT/bench_h264_30.mp4"
fi
# HAP from outside EVJ can have sizes that are not multiples of 4 (Review Focus 1). FFmpeg's
# encoder refuses them, so encode 64x48 (the padded texture) and declare 62x46 in the headers,
# which is what such files look like.
ff -f lavfi -i testsrc2=size=64x48:rate=30 -t 0.2 -c:v hap -format hap "$HERE/fixtures/hap1_62x46.mov"
python3 - "$HERE/fixtures/hap1_62x46.mov" <<'PY'
import struct, sys
p = sys.argv[1]; b = bytearray(open(p, 'rb').read())
s = b.index(b'stsd'); assert struct.unpack('>HH', b[s+44:s+48]) == (64, 48)
b[s+44:s+48] = struct.pack('>HH', 62, 46)           # sample description width / height
t = b.index(b'tkhd'); b[t+80:t+88] = struct.pack('>II', 62 << 16, 46 << 16)  # track size, 16.16
open(p, 'wb').write(b)
PY
ls -l "$OUT" "$HERE/fixtures"
