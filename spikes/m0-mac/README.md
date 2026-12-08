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
cargo run --release -- play <file>... [--outputs N] [--upload write|staging]
cargo run --release -- bench <secs> <file>... [--outputs N] [--upload write|staging] [--report path]
cargo build --release --target aarch64-apple-darwin   # Apple Silicon build check (cannot run here)
```

Bench media: `FFMPEG=/path/to/ffmpeg ./make-media.sh` writes 1080p clips to `~/.cache/evj-m0-media`
(outside the repo).
