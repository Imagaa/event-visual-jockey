#!/bin/sh
# Builds the LGPL FFmpeg EVJ bundles on macOS: universal (x86_64 + arm64) shared libraries and the
# `ffmpeg` program, macOS 12+, into third_party/ffmpeg-macos/{bin,lib,include,licenses}.
#
#   tools/build-ffmpeg-macos.sh            (from the repository root; Command Line Tools only)
#
# - LGPL v2.1+: no --enable-gpl / --enable-nonfree, no x264/x265; check with
#   `third_party/ffmpeg-macos/bin/ffmpeg -version` (no "--enable-gpl").
# - All decoders, demuxers, filters; encoders only what EVJ uses: hap (needs snappy, built here
#   from source with clang++ — no CMake), pcm_s16le (HAP audio) and mjpeg (test fixtures).
# - Libraries are installed with `@rpath/…` names; the program looks in ../lib and ../Frameworks
#   (EVJ.app/Contents/Resources/ffmpeg + Contents/Frameworks/*.dylib).
# - Sources are downloaded into a temporary directory, checked against the SHA-256 below, and
#   the whole temporary directory is deleted at the end (also on failure).
# - No nasm here: x86 assembly is disabled (slower x86_64 decoding of some codecs; EVJ only uses
#   FFmpeg as a fallback and for Convert to HAP).
set -eu

FFMPEG_VERSION=8.1.4
# FFmpeg publishes PGP signatures, not checksums: this is the SHA-256 of the tarball whose
# signature verified with the FFmpeg release key FCF986EA15E6E293A5644F10B4322F04D67658D8.
FFMPEG_SHA256=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
SNAPPY_VERSION=1.3.1
# GitHub tag archive; the same value as Homebrew's snappy formula.
SNAPPY_SHA256=893f708a0bf4b5529d555ffcee390e940e932fcf90261f682604475a76cd0247
MIN_MACOS=12.0
JOBS=${JOBS:-3}

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/third_party/ffmpeg-macos"
work=$(mktemp -d "${TMPDIR:-/tmp}/evj-ffmpeg-build.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM
export MACOSX_DEPLOYMENT_TARGET=$MIN_MACOS
start=$(date +%s)

fetch() { # url file sha256 → $work/dl-<file>/<file>
  dir="$work/dl-$2"
  mkdir "$dir"
  curl -sSfL --retry 3 -o "$dir/$2" "$1"
  got=$(shasum -a 256 "$dir/$2" | cut -d' ' -f1)
  if [ "$got" != "$3" ]; then
    echo "SHA-256 mismatch for $2: got $got, want $3" >&2
    exit 1
  fi
  echo "verified $2 ($got)"
}

fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz" "ffmpeg-$FFMPEG_VERSION.tar.xz" "$FFMPEG_SHA256"
fetch "https://github.com/google/snappy/archive/refs/tags/$SNAPPY_VERSION.tar.gz" "snappy-$SNAPPY_VERSION.tar.gz" "$SNAPPY_SHA256"
tar -xzf "$work/dl-snappy-$SNAPPY_VERSION.tar.gz/snappy-$SNAPPY_VERSION.tar.gz" -C "$work"
snappy_src="$work/snappy-$SNAPPY_VERSION"

# snappy: what its CMake would generate, written out (macOS, clang).
neon_for() { [ "$1" = arm64 ] && echo 1 || echo 0; }
build_snappy() { # arch → $work/snappy-<arch>/{include,lib}
  arch=$1
  dst="$work/snappy-$arch"
  mkdir -p "$dst/include" "$dst/lib" "$dst/obj"
  {
    echo '#ifndef THIRD_PARTY_SNAPPY_OPENSOURCE_CMAKE_CONFIG_H_'
    echo '#define THIRD_PARTY_SNAPPY_OPENSOURCE_CMAKE_CONFIG_H_'
    for d in HAVE_ATTRIBUTE_ALWAYS_INLINE HAVE_BUILTIN_CTZ HAVE_BUILTIN_EXPECT HAVE_BUILTIN_PREFETCH HAVE_FUNC_MMAP \
      HAVE_FUNC_SYSCONF HAVE_SYS_MMAN_H HAVE_SYS_RESOURCE_H HAVE_SYS_TIME_H HAVE_SYS_UIO_H HAVE_UNISTD_H; do
      echo "#define $d 1"
    done
    for d in HAVE_LIBLZO2 HAVE_LIBZ HAVE_LIBLZ4 HAVE_WINDOWS_H SNAPPY_HAVE_SSSE3 SNAPPY_HAVE_X86_CRC32 SNAPPY_HAVE_BMI2 \
      SNAPPY_RVV_1 SNAPPY_RVV_0_7 SNAPPY_HAVE_NEON_CRC32 SNAPPY_IS_BIG_ENDIAN; do
      echo "#define $d 0"
    done
    echo "#define SNAPPY_HAVE_NEON $(neon_for "$arch")"
    echo '#endif'
  } > "$dst/obj/config.h"
  major=${SNAPPY_VERSION%%.*}; rest=${SNAPPY_VERSION#*.}; minor=${rest%%.*}; patch=${rest#*.}
  sed -e 's/${HAVE_SYS_UIO_H_01}/1/g' -e "s/\${PROJECT_VERSION_MAJOR}/$major/" -e "s/\${PROJECT_VERSION_MINOR}/$minor/" \
    -e "s/\${PROJECT_VERSION_PATCH}/$patch/" "$snappy_src/snappy-stubs-public.h.in" > "$dst/include/snappy-stubs-public.h"
  cp "$snappy_src/snappy.h" "$snappy_src/snappy-c.h" "$snappy_src/snappy-sinksource.h" "$dst/include/"
  for f in snappy snappy-sinksource snappy-stubs-internal snappy-c; do
    clang++ -arch "$arch" -mmacosx-version-min=$MIN_MACOS -std=c++11 -O2 -DNDEBUG -DHAVE_CONFIG_H -fPIC \
      -I"$dst/obj" -I"$dst/include" -I"$snappy_src" -c "$snappy_src/$f.cc" -o "$dst/obj/$f.o"
  done
  libtool -static -o "$dst/lib/libsnappy.a" "$dst/obj"/*.o
  # FFmpeg's configure links the snappy check with -lstdc++, which macOS SDKs no longer have:
  # point it at libc++.
  ln -s "$(xcrun --show-sdk-path)/usr/lib/libc++.tbd" "$dst/lib/libstdc++.tbd"
}

configure_line() { # arch → the configure options (also recorded in the bundle)
  arch=$1
  set -- --prefix="$work/install-$arch" --arch="$arch" --target-os=darwin \
    --cc=clang --cxx=clang++ \
    --extra-cflags="-arch $arch -mmacosx-version-min=$MIN_MACOS -I$work/snappy-$arch/include" \
    --extra-cxxflags="-arch $arch -mmacosx-version-min=$MIN_MACOS" \
    --extra-ldflags="-arch $arch -mmacosx-version-min=$MIN_MACOS -L$work/snappy-$arch/lib" --extra-libs=-lc++ \
    --disable-gpl --disable-nonfree --disable-version3 \
    --enable-shared --disable-static --enable-libsnappy \
    --disable-doc --disable-network --disable-debug --disable-ffplay --disable-ffprobe \
    --disable-encoders --enable-encoder=hap,pcm_s16le,mjpeg \
    --disable-indevs --enable-indev=lavfi --disable-outdevs --disable-sdl2 --disable-xlib \
    --install-name-dir=@rpath \
    --extra-ldexeflags="-Wl,-rpath,@executable_path/../lib -Wl,-rpath,@executable_path/../Frameworks"
  if [ "$arch" = x86_64 ]; then set -- "$@" --disable-x86asm; fi
  if [ "$arch" != "$(uname -m)" ]; then set -- "$@" --enable-cross-compile; fi
  for a in "$@"; do printf '%s\n' "$a"; done
}

for arch in x86_64 arm64; do
  t0=$(date +%s)
  build_snappy "$arch"
  src="$work/ffmpeg-$arch"
  mkdir "$src"
  tar -xf "$work/dl-ffmpeg-$FFMPEG_VERSION.tar.xz/ffmpeg-$FFMPEG_VERSION.tar.xz" -C "$src" --strip-components 1
  (
    cd "$src"
    configure_line "$arch" > "$work/configure-$arch.txt"
    # One option per line (options contain spaces).
    tr '\n' '\0' < "$work/configure-$arch.txt" | xargs -0 ./configure > "$work/configure-$arch.log" 2>&1 || {
      tail -30 "$work/configure-$arch.log"; tail -40 ffbuild/config.log; exit 1
    }
    make -j"$JOBS" > "$work/make-$arch.log" 2>&1 || { tail -40 "$work/make-$arch.log"; exit 1; }
    make install > /dev/null
  )
  rm -rf "$src" # keep the peak disk use to one build tree
  echo "$arch built in $(( $(date +%s) - t0 )) s"
done

# Universal bundle.
rm -rf "$out"
mkdir -p "$out/bin" "$out/lib" "$out/licenses"
x86="$work/install-x86_64"
arm="$work/install-arm64"
lipo -create "$x86/bin/ffmpeg" "$arm/bin/ffmpeg" -output "$out/bin/ffmpeg"
for f in "$x86"/lib/*.dylib; do
  name=$(basename "$f")
  if [ -L "$f" ]; then
    cp -P "$f" "$out/lib/$name"
  else
    lipo -create "$f" "$arm/lib/$name" -output "$out/lib/$name"
  fi
done
# Headers are the same for both architectures (checked).
diff -r "$x86/include" "$arm/include" > /dev/null || { echo "x86_64 and arm64 headers differ" >&2; diff -r "$x86/include" "$arm/include" | head; exit 1; }
cp -R "$x86/include" "$out/include"
tar -xf "$work/dl-ffmpeg-$FFMPEG_VERSION.tar.xz/ffmpeg-$FFMPEG_VERSION.tar.xz" -C "$work" "ffmpeg-$FFMPEG_VERSION/COPYING.LGPLv2.1" "ffmpeg-$FFMPEG_VERSION/LICENSE.md"
cp "$work/ffmpeg-$FFMPEG_VERSION/COPYING.LGPLv2.1" "$out/licenses/FFmpeg-COPYING.LGPLv2.1"
cp "$work/ffmpeg-$FFMPEG_VERSION/LICENSE.md" "$out/licenses/FFmpeg-LICENSE.md"
cp "$snappy_src/COPYING" "$out/licenses/snappy-COPYING"
{
  echo "FFmpeg $FFMPEG_VERSION (sha256 $FFMPEG_SHA256), snappy $SNAPPY_VERSION (sha256 $SNAPPY_SHA256)"
  echo "Built $(date -u +%Y-%m-%dT%H:%M:%SZ) on macOS $(sw_vers -productVersion) $(uname -m), $(clang --version | head -1)"
  echo "Source: https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz (unmodified); build script: tools/build-ffmpeg-macos.sh"
  for arch in x86_64 arm64; do echo "configure ($arch):"; sed 's/^/  /' "$work/configure-$arch.txt"; done
} > "$out/BUILD-INFO.txt"
echo "done in $(( $(date +%s) - start )) s: $(du -sh "$out" | cut -f1) in $out"
lipo -archs "$out/bin/ffmpeg"
