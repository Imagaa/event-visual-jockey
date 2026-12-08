#!/usr/bin/env sh
# Regenerates the tiny test clips. Needs ffmpeg with the hap + h264_mf + prores_ks encoders (BtbN LGPL build has them).
set -e
out=crates/evj-media/tests/fixtures
mkdir -p "$out"
src="-f lavfi -i testsrc2=size=64x48:rate=30 -frames:v 3"
ffmpeg -y -v error $src -c:v hap -format hap -chunks 1 -compressor snappy "$out/hap1_64x48.mov"
ffmpeg -y -v error $src -c:v hap -format hap -chunks 4 -compressor snappy "$out/hap1_64x48_chunked.mov"
ffmpeg -y -v error $src -c:v hap -format hap -compressor none "$out/hap1_64x48_raw.mov"
ffmpeg -y -v error $src -c:v hap -format hap_alpha "$out/hap5_64x48.mov"
ffmpeg -y -v error $src -c:v hap -format hap_q "$out/hapq_64x48.mov"
ffmpeg -y -v error -f lavfi -i testsrc2=size=320x240:rate=30 -frames:v 30 -c:v h264_mf -pix_fmt nv12 "$out/h264_320x240.mp4"
ffmpeg -y -v error -i "$out/h264_320x240.mp4" -frames:v 1 -pix_fmt bgra -f rawvideo "$out/h264_320x240_f0.bgra"
ffmpeg -y -v error -f lavfi -i testsrc2=size=320x240:rate=30 -frames:v 5 -c:v prores_ks "$out/prores_320x240.mov"
head -c 4096 /dev/urandom > "$out/garbage.mov"
ffmpeg -y -v error -f lavfi -i color=c=red:s=64x36 -frames:v 1 "$out/red_64x36.png"
ffmpeg -y -v error -f lavfi -i color=c=blue:s=36x64 -frames:v 1 -q:v 2 "$out/blue_36x64.jpg"
ffmpeg -y -v error -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=1" -c:a libmp3lame -b:a 128k "$out/tone_44k_mono.mp3"
ffmpeg -y -v error -f lavfi -i testsrc2=size=320x240:rate=30 -f lavfi -i "sine=frequency=880:sample_rate=48000:duration=1" -ac 2 -frames:v 30 -c:v h264_mf -pix_fmt nv12 -c:a aac -shortest "$out/av_320x240.mp4"

# --- M2 (macOS media) fixtures; any recent ffmpeg (made with a GPL dev build on the Mac, never bundled) ---
# Images: EXIF orientation quadrants, 16-bit / gray PNG, WebP, CMYK JPEG.
ffmpeg -y -v error -f lavfi -i color=red:s=16x8 -f lavfi -i color=blue:s=16x8 -f lavfi -i color=lime:s=16x8 -f lavfi -i color=white:s=16x8 \
  -filter_complex "[0][1]hstack[t];[2][3]hstack[b];[t][b]vstack,format=yuvj444p" -frames:v 1 -q:v 1 "$out/quad_32x16.jpg"
ffmpeg -y -v error -f lavfi -i "color=c=0xFF8000:s=8x4,format=rgba,colorchannelmixer=aa=0.5" -frames:v 1 -pix_fmt rgba64be "$out/rgba16_8x4.png"
ffmpeg -y -v error -f lavfi -i "color=c=0x808080:s=8x4,format=rgba,colorchannelmixer=aa=0.25" -frames:v 1 -pix_fmt ya8 "$out/graya_8x4.png"
ffmpeg -y -v error -f lavfi -i "color=c=0x404040:s=8x4" -frames:v 1 -pix_fmt gray16be "$out/gray16_8x4.png"
ffmpeg -y -v error -f lavfi -i "color=c=0x00FF00:s=8x4" -frames:v 1 -c:v libwebp -lossless 1 "$out/green_8x4.webp"
# cmyk_16x8.jpg: a red 16x8 PNG through macOS `sips -s format jpeg -m ".../Generic CMYK Profile.icc"`, then its
# APP2 (ICC profile, 55 KB) segments removed; Adobe APP14 kept.
# Video the macOS decoder must cope with: HEVC Main 10, ProRes 4444 with alpha (left half opaque).
ffmpeg -y -v error -f lavfi -i testsrc2=size=64x64:rate=30 -frames:v 10 -c:v libx265 -x265-params log-level=error -pix_fmt yuv420p10le -tag:v hvc1 "$out/hevc10_64x64.mp4"
ffmpeg -y -v error -f lavfi -i "testsrc2=size=64x48:rate=30,format=yuva444p10le,geq=lum=lum(X\,Y):cb=cb(X\,Y):cr=cr(X\,Y):a=if(lt(X\,32)\,1023\,0)" \
  -frames:v 3 -c:v prores_ks -profile:v 4444 -pix_fmt yuva444p10le "$out/prores4444a_64x48.mov"
# Audio layouts the decoders must turn into stereo at the device rate: mono 22.05 kHz, 5.1 48 kHz.
ffmpeg -y -v error -f lavfi -i "sine=frequency=330:sample_rate=22050:duration=1" -ac 1 -c:a aac -b:a 32k "$out/tone_22k_mono.m4a"
ffmpeg -y -v error $(for f in 220 330 440 60 550 660; do printf -- '-f lavfi -i sine=frequency=%s:sample_rate=48000:duration=1 ' $f; done) \
  -filter_complex "[0][1][2][3][4][5]join=inputs=6:channel_layout=5.1[a]" -map "[a]" -c:a aac -b:a 96k "$out/tone_48k_51.m4a"
# 30-frame HAP for the staging path (64 px wide: 128-byte block rows, re-pitched to 256 in the slots).
ffmpeg -y -v error -f lavfi -i testsrc2=size=64x48:rate=30 -frames:v 30 -c:v hap -format hap -chunks 1 -compressor snappy "$out/hap1_64x48_30f.mov"
# DNxHR LB (smallest DNxHR size is 256x120): AVFoundation cannot decode it, FFmpeg can.
ffmpeg -y -v error -f lavfi -i "color=gray:s=256x128:rate=30" -frames:v 2 -c:v dnxhd -profile:v dnxhr_lb -pix_fmt yuv422p "$out/dnxhr_256x128.mov"
