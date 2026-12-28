#!/bin/bash
# Baut das Programm ohne Pfade dieses Rechners und daraus das Setup.
# Aufruf im Projektordner: bash tools/setup-bauen.sh [Zielordner]
set -e
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ziel=${1:-target/TakeDeck-$v}
export RUSTFLAGS="-Ctarget-feature=+crt-static --remap-path-prefix=$(cygpath -w "$PWD")=takedeck --remap-path-prefix=$(cygpath -w ~)=~ -Clink-arg=/PDBALTPATH:%_PDB%"
cargo build --offline --release --target-dir target/rel
mkdir -p "$ziel"
cp target/rel/release/takedeck.exe vendor/omt/libomt.dll vendor/omt/libvmx.dll "$ziel/"
"$ziel/takedeck.exe" --make-setup "$ziel/TakeDeck-$v-Setup.exe"
ls -l "$ziel"
