# EVJ M0 spike — macOS on wgpu

Throw-away test program that answers one question before the Mac port starts: can EVJ on
**wgpu (Metal)** play its show load smoothly on a Mac? It checks, on the owner's Intel MacBook
(i5-7360U, Iris Plus 640, macOS 13.7):

- HAP frames uploaded as BC1/BC3 textures (HAP decoder reused from `crates/evj-media` via `#[path]`);
- H.264 / ProRes through AVFoundation + VideoToolbox, NV12 IOSurface → `CVMetalTextureCache` →
  wgpu texture with no CPU copy, converted to RGB in EVJ's own shader;
- an egui-wgpu control window plus N output windows;
- `bench` numbers in the same format as `evj --bench` (see `docs/m0-mac-results.md`).

It is a standalone Cargo package (own `[workspace]`), so the EVJ workspace and the Windows build
are untouched. macOS only.

## Run

```sh
export CARGO_TARGET_DIR=$HOME/.cache/evj-target-m0 MACOSX_DEPLOYMENT_TARGET=12.0
cd spikes/m0-mac
cargo test --release                       # unit tests (need a Metal GPU)
cargo run --release -- probe               # adapter, BC / timestamp support, present modes, monitors
cargo run --release -- play <file>... [--outputs N] [--upload write|staging] [--fullscreen] [--no-ui] [--log path]
cargo run --release -- bench <secs> <file>... [same options] [--report path]
cargo build --release --target aarch64-apple-darwin   # Apple Silicon build check (cannot run here)
```

- `--log path`: one stats line per second (for runs nobody watches, e.g. over ssh);
  `--drop-output-at <secs>` releases the last output as if its close button had been clicked.
- `EVJ_M0_GPU_SAMPLE=<n>`: GPU time is sampled every n frames (default 30, 0 = off) because Intel Macs
  have no timestamp queries.
- Diagnostics: `hap-speed <file>` (HAP read + decompress rate), `vt-speed <file> [hold]` (VideoToolbox
  decode rate), `gpu-cost <hap>... [--upload]` (composition GPU time without windows).

Bench media: `FFMPEG=/path/to/ffmpeg ./make-media.sh` writes 1080p clips to `~/.cache/evj-m0-media`
(outside the repo, ~1.5 GB) and the 62×46 HAP fixture to `fixtures/`. The scenario matrix:
`BIN=$CARGO_TARGET_DIR/release/evj-m0-mac ./run-bench.sh` (waits for other builds before each run).
Results: `docs/m0-mac-results.md`.
