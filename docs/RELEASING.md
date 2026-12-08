# Releasing EVJ

The public repository gets one snapshot commit per release on `main`; a pushed tag `vX.Y.Z` makes GitHub Actions ([`.github/workflows/release.yml`](../.github/workflows/release.yml)) build the installer and publish the release.

1. Set `version = "X.Y.Z"` in `Cargo.toml` (workspace) and run `cargo build` so `Cargo.lock` follows.
2. Write the release text in `docs/release-notes/vX.Y.Z.md` (shown on the release page; English).
3. Update `README.md` (installer name in *Getting started*, *Status*) and commit.
4. Publish the snapshot and the tag:

   ```powershell
   $sha = git commit-tree "HEAD^{tree}" -p <previous public main> -m "EVJ — Event Visual Jockey vX.Y.Z"
   git tag -a vX.Y.Z $sha -m "EVJ vX.Y.Z"
   git push https://github.com/Imagaa/event-visual-jockey.git "${sha}:refs/heads/main" vX.Y.Z
   ```

5. Actions → **Release** runs (about 30–40 min with a cold cache): `EVJ-Setup-X.Y.Z.exe` and `EVJ-Setup-X.Y.Z.exe.sha256` appear on the release, which becomes the latest. The build fails early if `Cargo.toml` and the tag disagree.

To rebuild an existing tag (e.g. after a fix in the build scripts): Actions → Release → *Run workflow*, enter the tag; untick *publish* to only build (the installer is kept as a workflow artifact for 7 days).

Local build of the same installer: `tools\build-installer.ps1` → `dist\EVJ-Setup-<version>.exe` (needs Inno Setup 6).

## FFmpeg for macOS (LGPL, universal)

The Mac build bundles its own FFmpeg: decoding fallback for codecs AVFoundation cannot play
(DNxHD/DNxHR, …, the `ffmpeg` feature) and the `ffmpeg` program for **Convert to HAP**.

```sh
tools/build-ffmpeg-macos.sh        # on a Mac with the Command Line Tools; no Homebrew, CMake or nasm
```

- Downloads FFmpeg 8.1.4 (the series the Windows build uses with `ffmpeg-next` 9) and snappy 1.3.1
  into a temporary folder, checks their SHA-256 (written in the script; FFmpeg's was taken from the
  tarball whose PGP signature verified with the FFmpeg release key
  `FCF986EA15E6E293A5644F10B4322F04D67658D8`), builds x86_64 and arm64 (macOS 12+), joins them with
  `lipo` and deletes the temporary folder.
- Result in `third_party/ffmpeg-macos/` (git-ignored): `bin/ffmpeg`, `lib/*.dylib` (install names
  `@rpath/…`), `include/`, `licenses/`, `BUILD-INFO.txt` (versions, checksums, configure lines).
- **License: LGPL v2.1 or later.** No `--enable-gpl` / `--enable-nonfree` / `--enable-version3`, no
  x264/x265. Encoders: only `hap` (snappy, BSD-3-Clause, linked statically into libavcodec),
  `pcm_s16le` and `mjpeg`; all decoders, demuxers and filters. x86 assembly is off (no nasm), so
  some codecs decode slower on Intel Macs. `tests/convert.rs` → `ffmpeg_build_is_lgpl` checks the
  program's configuration and that every dylib is `x86_64 arm64`.
- What the app bundle gets (M6, `tools/build-macos.sh`): `bin/ffmpeg` → `EVJ.app/Contents/Resources/ffmpeg`
  (found there by `find_ffmpeg`; it looks for its libraries in `../lib` and `../Frameworks`), the
  `lib/*.dylib` → `Contents/Frameworks`, and `licenses/` + the LGPL notice in the app's documents.
  LGPL obligations: say that FFmpeg is used under the LGPL, ship the license, keep the libraries
  dynamic (replaceable), and point to the exact source (`BUILD-INFO.txt`: unmodified release
  tarball + this script).

Using it during development on the Mac:

```sh
export EVJ_FFMPEG=$PWD/third_party/ffmpeg-macos/bin/ffmpeg        # Convert to HAP, tests/convert.rs
export FFMPEG_DIR=$PWD/third_party/ffmpeg-macos                   # the `ffmpeg` feature (ffmpeg-sys-next)
export DYLD_LIBRARY_PATH=$FFMPEG_DIR/lib                          # test binaries have no rpath
cargo test -p evj-media --features ffmpeg
```

(`DYLD_*` variables are dropped when a system program such as `caffeinate` or `/bin/zsh` is
started: export them inside the shell that runs cargo, e.g. `caffeinate -i zsh -c 'export …; cargo test …'`.)
