# M0 Spike Mac (wgpu / Metal) — Results (2026-12-08)

**Question:** can EVJ on wgpu play its show load smoothly on a Mac?
**Machine (the owner's Mac, not a floor spec):** MacBook Pro, Intel Core i5-7360U (2 cores / 4 threads, 2.3 GHz),
Intel Iris Plus Graphics 640 (1.5 GB shared), 8 GB RAM, built-in Retina panel 2560×1600 at scale 2.0
(2880×1800 backing), 60 Hz, macOS 13.7.8, no Xcode (Command Line Tools only).
**Program:** `spikes/m0-mac` (standalone package, `cargo build --release`; wgpu 29 Metal, egui-wgpu 0.35,
winit 0.30). Bench: `run-bench.sh` → `evj-m0-mac bench 15 <clips> --upload write|staging`, 2 s warm-up,
3 rounds alternating write/staging per scenario (as the M5 A/B on Windows). Media: `make-media.sh`
(same HAP sources as `tools/make-bench-media.sh`; H.264 via libx264 12 Mb/s, GOP 60), 1080p60, 20 s.

## Verdict

**Yes, with one condition.** wgpu on Metal plays every M0 scenario on this 2017 dual-core MacBook (weaker than
EVJ's Windows floor spec) at the display rate, with GPU and CPU headroom left:

- **4× HAP 1080p60** composited: 59.1–59.2 fps windowed; **1 dropped frame in 15 s and p99 21–23 ms
  when the output is fullscreen** (Staging upload) — close to Windows M5 (3–5 dropped, p99 17–19 ms).
- **2× H.264 1080p60** (VideoToolbox, no CPU copy): 59.3–59.4 fps, the same jitter as an almost empty show.
- The windowed runs drop 5–15 frames per 15 s and have p99 25–35 ms, but **a near-empty show (one 64×48 clip)
  drops just as many**. That jitter comes from windowed presentation through the macOS compositor (and our
  Immediate-mode egui window on the same panel: without it the baseline halves to 4–7), not from EVJ's load.
  With the output fullscreen it is gone.

The condition: show outputs must be **fullscreen windows** (as EVJ already does on Windows), and the control
UI should not present on the show display with a free-running (Immediate) swap chain. Both are M3 design
points, not blockers.

## Risks answered

| Risk (spec §8.2/§8.3) | Verdict |
|---|---|
| BC textures on Metal (HAP) | **Works.** `TEXTURE_COMPRESSION_BC` on Iris Plus 640/Metal. GPU result vs a CPU BC decode (texpresso): mean abs diff 0.077 (Hap1), 0.077 (Hap5), 0.100 (HapQ YCoCg in the shader). HAP sizes that are not multiples of 4 (62×46 fixture) → 64×48 texture, cropped by UV, half-texel clamp, no validation error. Keep. |
| VideoToolbox → wgpu without CPU copy | **Works.** AVAssetReader NV12 (`420YpCbCr8BiPlanarVideoRange`, IOSurface + Metal compatible) → `CVMetalTextureCache` on wgpu's own `MTLDevice` → `hal::metal::Device::texture_from_raw` → `create_texture_from_hal`. 30/30 frames IOSurface-backed; NV12 → RGB in EVJ's shader (BT.601/709 limited range from the buffer's matrix attachment): diff 2.1 vs the Windows reference frame. Raw decode 1080p60 H.264: 100–190 fps on one thread; 1080p30: 164 fps. ProRes 320×240 decodes to NV12. Broken / truncated / missing files → `Err`, Objective-C exceptions caught (`objc2` `exception`). Keep. |
| egui-wgpu cost | **Small.** 0.4–0.9 ms CPU per frame for the control window. Its *present* is the cost: an Immediate-mode window on the show display doubles the windowed jitter (baseline 11–12 → 5–6 dropped / 15 s without it). M3: UI presents with Fifo on its own display, or at a lower rate. |
| Several windows + vsync | **Works, Fifo only.** Metal surfaces here offer `[Fifo, Immediate]` — no Mailbox. Two Fifo outputs on one display stay in lockstep (identical fps/p99/dropped per output). Set A (not build-checked): median 58.7 fps (write) / 54.2 fps (staging, 2 of 3 rounds hit by another session's build; the clean round: 59.5 fps, 5 dropped) with two overlapping 1920×1080 px windows. A clean set-B re-run was attempted but the Mac's screen had locked and gone to sleep, so nothing was presented (discarded; see below). Closing an output (test hook) releases it, the show goes on. `Outdated/Suboptimal` → reconfigure, `Lost` → new surface (coded, not provoked). |
| Upload Write vs Staging (HAP) | **Staging wins on render-thread time, ties on smoothness.** 4× HAP 1080p (6 MB/frame): Write costs 1.2–2.1 ms per frame on the render thread (`queue.write_texture`), Staging 0.02–0.03 ms. Dropped/p99: equal within noise windowed; fullscreen Staging 1/1 dropped vs Write 2/10. Staging shows more decoder-late frames (ring of 3 buffers that only come back after the copy + `map_async` callback on the next poll). |
| GPU headroom | **Enough.** No timestamp queries on this GPU, so GPU time is sampled as submit-to-idle. Offscreen (`gpu-cost`, no windows): 4× HAP composition + 1080p blit median 4.2 ms (p90 5.6), with 4 `write_texture` uploads 6.5 ms; 1 layer 2.9 ms (≈2.5 ms is fixed submit latency). In the app: composition 4.5–5.0 ms + outputs/UI 7 ms (that submit waits on drawables). |
| Display asleep / screen locked | **Nothing is presented**: Metal surfaces report `Occluded`, the loop spins (~450 fps, 45 % CPU) and the outputs show nothing. A set-B re-run of "4× HAP, 2 outputs" hit this (owner away, screen locked) and was discarded; `bench` now marks such reports `INVALID`. EVJ must hold a display-sleep assertion during a show (spec §8.1 evj-engine: `IOPMAssertion`) and throttle when every output is occluded. |
| Disk / decoder | Mean HAP read + decompress per frame: Hap1 0.25 ms, HapQ 0.45, Hap5 2.0, Hap1 "life" 0.9 ms — but worst frames 90–100 ms (Hap5 / life files, 8 GB RAM, media not fully in the page cache). Those stalls are the "late" frames in the tables. M2: read-ahead beyond 3 frames for HAP. |

## Numbers (15 s after 2 s warm-up, 60 Hz Retina panel at scale 2)

Median of the rounds (min–max). "fps / p99 / dropped" = the render loop, measured like `evj --bench`
(dropped = interval > 1.5 refresh periods; p99 = EVJ's nearest-rank method); "output 1" = present-to-present on
the first output window. Windows are 960×540 pt = 1920×1080 px; "fullscreen" = macOS simple fullscreen on the
built-in panel (surface 2880×1800 px, the 1920×1080 composition scaled up). Set **B** runs were repeated
automatically when another build started on the Mac during the run; set **A** runs were not (see below).

| Scenario | Upload | fps | p99 ms | dropped / 15 s | output 1: fps · p99 · dropped | upload ms | GPU ms comp + out/UI | CPU % | runs |
|---|---|---|---|---|---|---|---|---|---|
| Baseline: 1× tiny HAP (64×48), windowed | write | 58.7 (58.7–58.9) | 34.1 (25.2–41.1) | 11 (8–15) | 57.2 · 34.1 · 14 | 0.06 | 2.4 + 6.8 | 6 | 3 (B) |
| Baseline: 1× tiny HAP (64×48), windowed | staging | 58.7 (58.6–59.3) | 28.4 (27.5–33.3) | 12 (12–12) | 57.3 · 30.8 · 13 | 0.01 | 2.5 + 6.5 | 6 | 3 (B) |
| Baseline, no control window | write | 59.3 (59.2–59.4) | 21.4 (20.5–22.4) | 6 (5–7) | 58.2 · 22.2 · 6 | 0.09 | 2.5 + 5.0 | 4 | 2 (B) |
| Baseline, no control window | staging | 59.2 (59.2–59.3) | 22.1 (22.1–22.1) | 5 (4–6) | 57.9 · 22.4 · 6 | 0.01 | 2.8 + 6.5 | 4 | 2 (B) |
| 4× HAP 1080p60 (Hap1, HapQ, Hap5, Hap1) | write | 59.1 (58.5–59.5) | 30.6 (26.6–71.2) | 13 (9–14) | 57.7 · 31.2 · 14 | 1.24 | 4.5 + 7.0 | 15 | 3 (B) |
| 4× HAP 1080p60 (Hap1, HapQ, Hap5, Hap1) | staging | 59.2 (58.7–59.7) | 27.1 (24.2–44.4) | 9 (9–12) | 57.8 · 27.5 · 11 | 0.02 | 5.0 + 6.8 | 15 | 3 (B) |
| 4× HAP 1080p60, output fullscreen 2880×1800 | write | 60.6 (60.5–60.7) | 22.9 (20.0–25.9) | 6 (2–10) | 59.0 · 24.5 · 5 | 2.05 | 4.5 + 7.1 | 22 | 2 (B) |
| 4× HAP 1080p60, output fullscreen 2880×1800 | staging | 60.7 (60.7–60.7) | 20.9 (20.9–21.0) | 1 (1–1) | 59.3 · 23.1 · 1 | 0.03 | 4.6 + 7.3 | 18 | 2 (B) |
| 2× H.264 1080p60 | write | 59.4 (59.2–59.4) | 25.6 (22.6–28.7) | 10 (9–15) | 57.8 · 25.8 · 12 | 0.01 | 5.7 + 7.1 | 9 | 3 (B) |
| 2× H.264 1080p60 | staging | 59.3 (55.3–59.9) | 22.7 (21.7–101.6) | 8 (6–20) | 57.8 · 24.9 · 9 | 0.01 | 5.4 + 7.1 | 9 | 3 (B) |
| HAP + H.264 1080p60 | write | 60.0 (59.0–60.1) | 23.6 (20.2–24.5) | 6 (3–8) | 58.3 · 24.9 · 9 | 0.37 | 5.8 + 7.8 | 10 | 3 (A) |
| HAP + H.264 1080p60 | staging | 59.9 (55.0–60.1) | 24.4 (22.6–97.1) | 7 (6–27) | 58.2 · 25.1 · 9 | 0.02 | 5.4 + 7.6 | 9 | 3 (A) |
| 2× HAP + 1× H.264 1080p30 | write | 59.7 (55.4–60.3) | 24.8 (24.6–69.9) | 10 (9–28) | 58.2 · 25.3 · 11 | 0.79 | 6.7 + 6.9 | 11 | 3 (A) |
| 2× HAP + 1× H.264 1080p30 | staging | 59.5 (58.1–60.2) | 27.1 (25.2–33.2) | 12 (8–12) | 58.0 · 28.1 · 12 | 0.02 | 6.8 + 7.1 | 11 | 3 (A) |
| 4× HAP, 2 outputs | write | 58.7 (55.2–59.9) | 32.5 (25.2–67.6) | 13 (9–57) | 57.2 · 36.6 · 12 | 1.83 | 5.5 + 7.2 | 21 | 3 (A) |
| 4× HAP, 2 outputs | staging | 54.2 (53.6–59.5) | 66.3 (22.8–95.3) | 39 (5–55) | 55.3 · 56.4 · 40 | 0.09 | 5.1 + 6.2 | 22 | 3 (A) |

In fullscreen the loop rate is slightly above 60: some iterations got no drawable in time and presented nothing;
the "output 1" column is the presented rate (59.0–59.3 fps, 1–5 dropped).

For comparison, Windows M0/M5 (Ryzen 7 5700U + Vega 8): 4× HAP 59.7–59.9 fps, p99 17.2 ms,
2–5 dropped; 2× H.264 60.0 fps, 0 dropped. Not the same hardware: the Mac numbers are recorded, not compared.

How the numbers were taken, and their limits:

- The Mac was in use during the bench (VS Code, Safari; other agent sessions building on the same 2-core CPU).
  `run-bench.sh` waits until no `cargo`/`rustc` runs before each run. In set A (first pass, all five
  scenarios) a build could still start during a run; the bad rounds there (fps 53–55, p99 66–102 ms, e.g.
  "4× HAP, 2 outputs / staging" rounds 1–2) line up with those builds. Set B re-runs a round when a build
  appeared during it. 4× HAP, 2× H.264, the baselines and fullscreen are set B.
- GPU time: sampled every 30 frames by waiting for the GPU to go idle, submitting, and timing until idle again.
  That stall is self-inflicted, so the frame interval that contains it is left out of fps/p99/dropped (≈3 % of
  intervals, listed in each report).
- "late" = render frames on which a layer showed a frame that should already have been replaced (decoder
  behind). It does not drop render frames.

Per-round values (set B, then set A):

Set B:

| Scenario | Upload | fps | p99 ms | dropped | upload ms | GPU ms (comp + out/UI) | acquire ms | CPU % | ui ms | late frames per layer |
|---|---|---|---|---|---|---|---|---|---|---|
| baseline | write | 58.9 / 58.7 / 58.7 | 25.2 / 41.1 / 34.1 | 8 / 15 / 11 | 0.06 / 0.06 / 0.07 | 9.5 / 9.3 / 9.2 (2.2 / 2.7 / 2.4 + 7.3 / 6.6 / 6.8) | 14.1 / 14.4 / 14.2 | 6 / 5 / 6 | 0.43 / 0.49 / 0.45 | 1 / 0 / 0 |
| baseline | staging | 59.3 / 58.6 / 58.7 | 28.4 / 33.3 / 27.5 | 12 / 12 / 12 | 0.01 / 0.04 / 0.00 | 8.8 / 9.0 / 9.5 (2.6 / 2.5 / 2.5 + 6.2 / 6.5 / 6.9) | 14.0 / 14.1 / 14.3 | 6 / 6 / 6 | 0.45 / 0.46 / 0.46 | 2 / 0 / 1 |
| baseline_noui | write | 59.2 / 59.4 | 20.5 / 22.4 | 5 / 7 | 0.07 / 0.10 | 6.7 / 8.1 (2.2 / 2.7 + 4.5 / 5.4) | 15.2 / 15.1 | 4 / 5 | 0.07 / 0.05 | 0 / 0 |
| baseline_noui | staging | 59.2 / 59.3 | 22.1 / 22.1 | 4 / 6 | 0.00 / 0.01 | 10.7 / 8.0 (2.2 / 3.3 + 8.4 / 4.7) | 15.2 / 14.6 | 4 / 5 | 0.12 / 0.06 | 2 / 0 |
| hap4_fullscreen | write | 60.5 / 60.7 | 25.9 / 20.0 | 10 / 2 | 2.09 / 2.01 | 11.5 / 11.8 (4.4 / 4.7 + 7.2 / 7.1) | 10.4 / 10.9 | 23 / 22 | 0.90 / 0.86 | 2,2,2,0 / 0,0,0,0 |
| hap4_fullscreen | staging | 60.7 / 60.7 | 21.0 / 20.9 | 1 / 1 | 0.03 / 0.03 | 11.9 / 11.9 (4.6 / 4.6 + 7.3 / 7.3) | 12.6 / 12.5 | 18 / 18 | 0.76 / 0.75 | 0,0,2,0 / 0,0,0,0 |
| hap4 | write | 59.5 / 59.1 / 58.5 | 26.6 / 30.6 / 71.2 | 9 / 14 / 13 | 1.24 / 1.21 / 1.25 | 11.5 / 11.2 / 12.3 (4.5 / 4.4 / 4.6 + 7.0 / 6.8 / 7.7) | 12.7 / 12.8 / 12.9 | 15 / 15 / 14 | 0.62 / 0.50 / 0.55 | 7,7,10,7 / 7,7,9,7 / 10,9,14,11 |
| hap4 | staging | 59.2 / 59.7 / 58.7 | 27.1 / 24.2 / 44.4 | 12 / 9 / 9 | 0.02 / 0.02 / 0.02 | 11.7 / 11.7 / 12.4 (5.0 / 4.9 / 5.4 + 6.7 / 6.8 / 7.0) | 13.2 / 13.2 / 13.2 | 16 / 15 / 15 | 0.59 / 0.58 / 0.63 | 19,24,29,24 / 14,19,26,21 / 19,19,33,21 |
| h264x2 | write | 59.4 / 59.4 / 59.2 | 28.7 / 22.6 / 25.6 | 15 / 10 / 9 | 0.01 / 0.01 / 0.01 | 15.7 / 12.2 / 12.8 (8.4 / 5.3 / 5.7 + 7.3 / 6.9 / 7.1) | 14.2 / 14.2 / 14.1 | 9 / 9 / 9 | 0.46 / 0.43 / 0.56 | 9,8 / 6,6 / 19,19 |
| h264x2 | staging | 55.3 / 59.9 / 59.3 | 101.6 / 21.7 / 22.7 | 20 / 6 / 8 | 0.01 / 0.01 / 0.01 | 11.5 / 12.7 / 12.5 (6.2 / 5.2 / 5.4 + 5.4 / 7.5 / 7.1) | 14.2 / 14.1 / 14.0 | 8 / 9 / 9 | 0.62 / 0.44 / 0.56 | 77,78 / 3,3 / 37,36 |

Set A:

| Scenario | Upload | fps | p99 ms | dropped | upload ms | GPU ms (comp + out/UI) | acquire ms | CPU % | ui ms | late frames per layer |
|---|---|---|---|---|---|---|---|---|---|---|
| hap4 | write | 51.4 / 58.6 / 58.5 | 97.4 / 38.0 / 35.4 | 55 / 19 / 20 | 3.20 / 2.29 / 2.77 | 31.1 / 9.8 / 9.3 (24.0 / 5.4 / 5.6 + 7.1 / 4.4 / 3.8) | 9.4 / 10.7 / 10.1 | 20 / 18 / 21 | 1.59 / 0.64 / 0.80 | 52,52,120,53 / 9,9,9,8 / 5,5,5,5 |
| hap4 | staging | 54.3 / 58.0 / 58.3 | 102.3 / 28.0 / 25.9 | 52 / 12 / 8 | 0.05 / 0.03 / 0.02 | 12.3 / 9.6 / 10.2 (5.8 / 5.4 / 5.4 + 6.5 / 4.1 / 4.8) | 10.1 / 11.7 / 11.7 | 22 / 18 / 20 | 1.29 / 0.82 / 0.78 | 59,77,269,103 / 18,21,42,25 / 12,15,27,16 |
| h264x2 | write | 58.4 / 59.7 / 58.4 | 56.8 / 26.6 / 43.6 | 17 / 10 / 13 | 0.06 / 0.01 / 0.01 | 11.7 / 12.3 / 12.1 (5.9 / 5.6 / 5.4 + 5.8 / 6.7 / 6.6) | 13.7 / 14.2 / 14.2 | 9 / 9 / 9 | 0.74 / 0.44 / 0.58 | 64,60 / 12,9 / 16,14 |
| h264x2 | staging | 59.4 / 58.5 / 56.9 | 27.6 / 25.1 / 88.9 | 9 / 11 / 24 | 0.01 / 0.01 / 0.01 | 12.1 / 11.4 / 16.2 (5.8 / 5.5 / 10.2 + 6.2 / 5.9 / 6.0) | 13.9 / 13.8 / 14.2 | 9 / 10 / 9 | 0.45 / 0.64 / 0.79 | 10,10 / 180,182 / 62,63 |
| hap_h264 | write | 59.0 / 60.0 / 60.1 | 24.5 / 23.6 / 20.2 | 6 / 8 / 3 | 0.31 / 0.37 / 0.41 | 14.0 / 13.6 / 13.2 (6.9 / 5.8 / 5.4 + 7.1 / 7.8 / 7.8) | 13.9 / 12.9 / 13.3 | 8 / 10 / 10 | 0.50 / 0.65 / 0.57 | 5,4 / 2,29 / 5,26 |
| hap_h264 | staging | 55.0 / 60.1 / 59.9 | 97.1 / 24.4 / 22.6 | 27 / 7 / 6 | 0.18 / 0.01 / 0.02 | 12.8 / 13.3 / 13.2 (5.4 / 5.4 / 5.6 + 7.4 / 7.9 / 7.6) | 13.6 / 13.6 / 13.5 | 9 / 9 / 9 | 0.71 / 0.59 / 0.55 | 59,107 / 6,20 / 12,15 |
| hap2_h264-30 | write | 60.3 / 55.4 / 59.7 | 24.8 / 69.9 / 24.6 | 9 / 28 / 10 | 0.74 / 1.13 / 0.79 | 13.6 / 16.4 / 13.7 (6.7 / 9.5 / 6.6 + 6.9 / 6.9 / 7.1) | 12.9 / 12.7 / 13.2 | 11 / 12 / 10 | 0.62 / 0.78 / 0.54 | 5,5,0 / 27,26,35 / 5,5,0 |
| hap2_h264-30 | staging | 59.5 / 60.2 / 58.1 | 27.1 / 25.2 / 33.2 | 12 / 8 / 12 | 0.01 / 0.02 / 0.02 | 13.6 / 14.5 / 17.3 (6.5 / 6.8 / 10.5 + 7.1 / 7.7 / 6.8) | 13.2 / 13.4 / 13.5 | 11 / 11 / 10 | 0.63 / 0.47 / 0.63 | 12,15,2 / 13,15,0 / 31,38,40 |
| hap4_out2 | write | 55.2 / 59.9 / 58.7 | 67.6 / 25.2 / 32.5 | 57 / 9 / 13 | 3.92 / 1.72 / 1.83 | 10.8 / 14.5 / 12.1 (5.5 / 7.3 / 4.4 + 5.2 / 7.2 / 7.7) | 6.9 / 11.7 / 11.0 | 26 / 17 / 21 | 1.40 / 0.56 / 0.67 | 12,14,55,12 / 6,6,5,6 / 8,7,9,8 |
|  | round 1 outputs | 1920x1080 Fifo 54.4 fps p99 67.63 dropped 56 ; 1920x1080 Fifo 54.4 fps p99 67.63 dropped 56 | | | | | | | | |
|  | round 2 outputs | 1920x1080 Fifo 57.8 fps p99 33.93 dropped 11 ; 1920x1080 Fifo 57.8 fps p99 33.94 dropped 11 | | | | | | | | |
|  | round 3 outputs | 1920x1080 Fifo 57.2 fps p99 36.57 dropped 12 ; 1920x1080 Fifo 57.2 fps p99 36.57 dropped 12 | | | | | | | | |
| hap4_out2 | staging | 54.2 / 53.6 / 59.5 | 66.3 / 95.3 / 22.8 | 39 / 55 / 5 | 0.09 / 0.13 / 0.03 | 10.4 / 12.1 / 12.9 (5.1 / 5.8 / 4.9 + 5.4 / 6.2 / 8.0) | 9.1 / 8.0 / 12.2 | 22 / 28 / 18 | 1.32 / 1.73 / 0.61 | 38,44,166,49 / 50,56,212,65 / 7,8,22,10 |
|  | round 1 outputs | 1920x1080 Fifo 55.3 fps p99 56.39 dropped 40 ; 1920x1080 Fifo 55.3 fps p99 56.45 dropped 39 | | | | | | | | |
|  | round 2 outputs | 1920x1080 Fifo 52.8 fps p99 80.21 dropped 46 ; 1920x1080 Fifo 52.8 fps p99 80.24 dropped 47 | | | | | | | | |
|  | round 3 outputs | 1920x1080 Fifo 58.0 fps p99 25.24 dropped 9 ; 1920x1080 Fifo 58.0 fps p99 25.23 dropped 9 | | | | | | | | |

Raw reports: `~/.cache/evj-m0-bench` (set A) and `~/.cache/evj-m0-bench2` (set B) on the Mac (not in the repo).

## Recommendation for M1

1. **Upload: Staging ring**, deeper than 3 (4–5 buffers per HAP layer) and the decoder re-armed as soon as the
   copy is done, so the decoder is never starved; keep `write_texture` as fallback. Not measured here and worth
   one A/B in M1: `queue.write_texture` *from the decoder thread* (wgpu's queue is thread-safe), which would
   take Write's 1–2 ms off the render thread without the mapped ring.
2. **Present modes:** Fifo on every output (Metal has no Mailbox; Immediate tears). Show outputs fullscreen
   (simple fullscreen, no Space animation). The control window must not present Immediate on the show display.
3. **No blockers** for M1. Keep NV12 → RGB in our shader, the IOSurface path for VideoToolbox, BC for HAP.
4. Prevent display sleep during a show and throttle the render loop when all outputs are occluded (see risks).
5. Carry over: HAP read-ahead (disk stalls), timestamp queries are not available on Intel Macs (keep the
   sampled submit-to-idle fallback or Metal counters later), surface `Lost`/monitor unplug still untested.

## Build status

- `cargo test --release` on the Mac: **22 passed** (gpu 1, hap_tex 5, vt 6, stats 4, upload 1, player 3, bench 2).
- `cargo build --release --target aarch64-apple-darwin`: **ok** (Tasks 1, 3 and 5; cannot be run here).
- macOS 13.7.8, `MACOSX_DEPLOYMENT_TARGET=12.0`, wgpu 29.0.4, egui-wgpu 0.35, winit 0.30.13, objc2 0.6.

## Not answered yet

- Apple Silicon (aarch64 builds, never ran), other Intel Macs, macOS 12 (deployment target only).
- Windows on wgpu/DX12 (M5).
- External monitor / projector: fullscreen on a second display, hotplug, `SurfaceError::Lost` for real.
- Long soak, device loss, audio.
- Visual checks below (smoothness by eye, Retina not cropped, the window close button).

## Re-bench after the review (8 Dec 2026, 15:28–15:37)

The final review (`.superpowers/serah-terima/LAPORAN-m0-mac-penilaian.md`, not in git) found that the
output column excluded the wrong interval around each GPU-sampling stall (fixed in `4e8d2ce`) and that
several conclusions rested on noisy set-A runs. Re-run with the fixed binary, screen on, no other
build running (load 2–8), 15 s × 2 rounds per upload mode. `gs0` = GPU sampling off
(`EVJ_M0_GPU_SAMPLE=0`, cleanest smoothness numbers), `gs30` = sampling every 30 frames.

| Scenario | Upload | output fps | p99 ms | dropped / 15 s | late decoder frames |
|---|---|---|---|---|---|
| 4× HAP 1080p60, fullscreen, gs0 | write | 60.0 / 60.0 | 17.9 / 17.8 | 0 / 0 | 0 |
| 4× HAP 1080p60, fullscreen, gs0 | staging | 60.0 / 60.0 | 19.1 / 18.0 | 1 / 0 | 0 |
| 4× HAP, fullscreen, no control window, gs0 | write | 60.0 / 60.0 | 17.1 / 17.2 | 0 / 0 | 0 |
| 4× HAP, fullscreen, no control window, gs0 | staging | 60.0 / 60.0 | 18.5 / 18.2 | 0 / 0 | 0 |
| 4× HAP, fullscreen, gs30 | write | 60.9 / 60.9 | 18.3 / 18.9 | 0 / 1 | 0 |
| 4× HAP, fullscreen, gs30 | staging | 60.8 / 60.9 | 18.6 / 18.3 | 0 / 0 | 0 |
| 4× HAP, 2 windowed outputs, gs0 | write | 59.7 / 60.0 | 17.9 / 17.5 | 1 / 0 (both outputs) | 1 / 0 per layer |
| 4× HAP, 2 windowed outputs, gs0 | staging | 59.7 / 59.2 | 19.0 / 18.1 | 1 / 3 (both outputs) | 1–2 / 4–10 per layer |
| tiny HAP baseline, windowed, no control window, gs0 | write | 59.3 / 58.1 | 23.9 / 22.7 | 7 / 9 | 0–1 |
| tiny HAP baseline, windowed, no control window, gs0 | staging | 59.7 / 59.7 | 19.9 / 22.0 | 2 / 9 | 0 |
| tiny HAP baseline, windowed, no control window, gs30 | write | 60.5 / 60.3 | 18.6 / 18.0 | 0 / 1 | 0 |
| tiny HAP baseline, windowed, no control window, gs30 | staging | 60.5 / 60.1 | 18.2 / 18.9 | 0 / 1 | 0 |

(fps slightly above 60 with gs30 = the excluded stall intervals; the frame count is unaffected.)

What changes in the verdicts:
- **4× HAP 1080p60 fullscreen is clean:** 0–1 dropped per 15 s, p99 17–19 ms, with either upload
  mode, with or without GPU sampling and with or without the control window — the same class as the
  Windows M1 bench on Vega 8 (60.0 fps, p99 17.0 ms, 7 dropped / 20 s).
- **Two outputs:** clean too (0–3 dropped) — but both were windows on the same built-in display;
  outputs on **different displays** remain untested (M3).
- **Staging vs Write:** equal smoothness at the output, but the 3-deep staging ring delivers late
  decoder frames under two outputs (up to 10 per layer per 15 s, Write: 0–1). M1 makes the ring 5 deep
  and measures it again; until then Staging is "promising", not proven.
- **Windowed jitter** of a near-empty show still varies (2–9 dropped) between rounds: it is macOS
  windowed presentation, not EVJ load; show outputs stay fullscreen.
- Still open from the review: unexplained 70–100 ms hitches seen once each in earlier set B runs (not
  reproduced here); odd-size padding tests cannot detect padding bleed; truncated-file / ProRes tests
  accept either outcome; HEVC 10-bit untested; outputs on different displays untested.

## M1 follow-up

M1 built the graphics engine on wgpu (`crates/evj-gpu`) with these recommendations applied: a 5-slot
staging ring for HAP (Write kept as `Texture::upload`), Fifo output surfaces, NV12 / YCoCg conversion in
EVJ's own shader, and an optional GPU timer that stays off on this Iris Plus 640 (no timestamp queries).
Status and what is still open: [PRD-STATUS → Mesin grafis wgpu](PRD-STATUS.md#mesin-grafis-wgpu-cratesevj-gpu-m1-versi-mac-sejak-2026-12).
The staging-vs-write A/B under two outputs is re-measured when the engine moves over (M3).

## Perlu dicek pemilik di Mac

> **Hasil cek pemilik (8 Des 2026):** langkah 1–6 sudah dicoba di MacBook Intel pemilik — tidak ada error; gerak mulus, gambar utuh di Retina, menutup output 2 tidak menghentikan output 1, menutup control menghentikan aplikasi.

Saya menjalankan semuanya lewat ssh: jendela bisa dibuka dan angka tercatat, tetapi saya **tidak bisa melihat
layar** (tangkapan layar dari ssh hanya menampilkan wallpaper). Mohon dicek langsung di Mac:

1. Buka **Terminal** di Mac, lalu tempel:

   ```sh
   ~/.cache/evj-target-m0/release/evj-m0-mac play ~/.cache/evj-m0-media/bench_hap1.mov ~/.cache/evj-m0-media/bench_h264.mp4 --outputs 2
   ```

   Muncul tiga jendela: **EVJ M0 output 1**, **EVJ M0 output 2**, dan **EVJ M0 control** (angka-angka).
2. **Gerak mulus:** kedua jendela output menampilkan gambar yang **sama** (pola warna testsrc2 dengan angka
   yang berjalan) dan bergerak **halus**, tanpa patah-patah atau sobek (garis horizontal).
3. **Gambar utuh di layar Retina:** di jendela kontrol, baris output menulis `1920x1080 px (scale 2)`. Gambar
   di jendela output harus **utuh** — keempat tepi pola terlihat, tidak ada bagian yang terpotong. Tarik sudut
   jendela untuk mengubah ukurannya: gambar ikut **mengecil/membesar** (boleh agak gepeng), **tidak terpotong**.
4. **Tutup satu output:** klik tombol merah di **EVJ M0 output 2**. Output 1 harus **tetap jalan**, dan di
   jendela kontrol tinggal satu baris output.
5. (Kalau ada monitor/proyektor) seret output 1 ke layar itu: gambar tetap utuh, angka `scale` berubah
   (biasanya 1).
6. Selesai: tutup jendela **EVJ M0 control** (aplikasi berhenti).

Kalau ada yang tidak sesuai (patah-patah, terpotong, aplikasi ikut tertutup), cukup tulis nomor langkahnya.

Bersih-bersih (setelah selesai mengecek; menghapus ±4 GB di Mac):

```sh
rm -rf ~/.cache/evj-m0-media ~/.cache/evj-target-m0 ~/.cache/evj-m0-src ~/.cache/evj-m0-bench ~/.cache/evj-m0-bench2 ~/.cache/evj-m0-logs
```
