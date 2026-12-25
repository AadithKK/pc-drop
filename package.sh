#!/bin/sh
# Builds the programs and puts what a PC needs in "dist/PC Drop",
# and the installer that holds it in "dist/PC-Drop-Setup.exe".
set -eu
cd "$(dirname "$0")"
# Without the names of this computer's folders in the programs. This replaces
# the flags in .cargo/config.toml, so those are repeated.
us=$(printf '\037')
cargo_home=$(cygpath -w "${CARGO_HOME:-$HOME/.cargo}")
flags="-Ctarget-feature=+crt-static"
flags="$flags$us--remap-path-prefix=$cargo_home=cargo"
flags="$flags$us--remap-path-prefix=$(cygpath -w "$(rustc --print sysroot)")=rust"
export CARGO_ENCODED_RUSTFLAGS="$flags$us--remap-path-prefix=$(pwd -W | tr / '\\')=pcdrop"
cargo build --release -p pcdrop --bins
bin=${CARGO_TARGET_DIR:-target}/release
out="dist/PC Drop"
rm -rf "$out"
mkdir -p "$out/driver" "$out/licenses"
cp "$bin/pcdrop.exe" "$bin/pcdrop-service.exe" vendor/wintun/wintun.dll "$out/"
cp driver/prebuilt/pcdrop_regs.* "$out/driver/"
cp installer/* README.md "$out/"
cp LICENSE NOTICE.md "$out/licenses/"
cp vendor/LICENSE "$out/licenses/LICENSE.owly"
cp vendor/wintun/LICENSE.txt "$out/licenses/LICENSE.wintun"
cp driver/LICENSE.winawdl crates/ac3168/licenses/LICENSE.openbsd-iwm \
  crates/ac3168/firmware/LICENCE.iwlwifi_firmware "$out/licenses/"
# And all of that in one file.
PCDROP_DIST="$(cd "$out" && pwd -W)" cargo build --release -p pcdrop-setup
cp "$bin/pcdrop-setup.exe" dist/PC-Drop-Setup.exe
ls -l dist "$out" "$out/driver" "$out/licenses"
