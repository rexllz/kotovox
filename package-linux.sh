#!/bin/sh
# Build the Linux package: dist/kotovox-VERSION-linux-ARCH.tar.gz and its checksum.
# It runs on the builder's glibc and Fcitx or newer, so build on an old distribution.
set -eu
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name="kotovox-$version-linux-$(uname -m)"
target=${CARGO_TARGET_DIR:-target}
# Keep the builder's own directories out of the programs.
RUSTFLAGS="--remap-path-prefix=$PWD=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
    ./install.sh --build-only
mkdir -p dist
stage=$(mktemp -d dist/stage.XXXXXXXX)
trap 'rm -rf "./$stage"' EXIT
out="$stage/$name"
mkdir -p "$out/bin" "$out/data"
install -m755 "$target/release/kotovox" "$target/release/kotovox-voice" "$target/release/libkotovox.so" "$out/bin/"
install -m755 install.sh "$out/"
install -m644 LICENSE THIRD_PARTY_NOTICES.md THIRD-PARTY-LICENSES.txt "$out/"
install -m644 data/tech.txt crates/kotovox-fcitx/data/addon.conf crates/kotovox-fcitx/data/inputmethod.conf "$out/data/"
sed "s/@VERSION@/$version/g" docs/bundle.md > "$out/README.md"
"$out/bin/kotovox" --version
"$out/bin/kotovox-voice" --version
tar -C "$stage" --sort=name --mtime="@$(git log -1 --format=%ct 2>/dev/null || date +%s)" \
    --owner=0 --group=0 --numeric-owner -cf - "$name" | gzip -9n > "dist/$name.tar.gz"
(cd dist && sha256sum "$name.tar.gz" | tee SHA256SUMS)
