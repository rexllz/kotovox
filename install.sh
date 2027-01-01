#!/usr/bin/env bash
# Installs kotovox for the current user. No administrator rights are needed.
# A source checkout is built first. The Linux package brings its programs in bin/.
#   ./install.sh              install typing, upgrade voice only if already installed
#   ./install.sh --voice      add local dictation with X-ASR and Evil-1
#   ./install.sh --voice-verbatim  alias for --voice
#   ./install.sh --no-voice   skip voice even on upgrades
#   ./install.sh --build-only build all binaries without installing or fetching models
#   ./install.sh --uninstall  remove installed files, keep settings and personal data
set -euo pipefail
cd "$(dirname "$0")"

usage() {
  echo "Run ./install.sh --help for installation options." >&2
  exit 2
}
if (( $# > 1 )); then usage; fi
if [[ ${1:-} == --help || ${1:-} == -h ]]; then
  echo "Usage: ./install.sh [OPTION]"
  echo "  no option          Install typing or upgrade an existing installation"
  echo "  --voice            Add local verbatim dictation with X-ASR and Evil-1"
  echo "  --voice-verbatim   Alias for --voice"
  echo "  --no-voice         Install typing and leave any voice files alone"
  echo "  --build-only       Compile without installing or fetching models"
  echo "  --uninstall        Remove the installation, keeping settings and personal data"
  echo "See THIRD_PARTY_NOTICES.md for model licenses."
  exit 0
fi

data="${XDG_DATA_HOME:-$HOME/.local/share}"
own="$data/kotovox"
lib="$HOME/.local/lib/kotovox"
bin="$HOME/.local/bin"
addon="$data/fcitx5/addon/kotovox.conf"
method="$data/fcitx5/inputmethod/kotovox.conf"
release="${CARGO_TARGET_DIR:-target}/release"
packaged=false
if [[ ! -e Cargo.toml && -x bin/kotovox ]]; then
  packaged=true
  release=bin
fi
# What we need from the pinned archive. Never remove other models in this folder.
voice_files=(encoder-epoch-99-avg-1.int8.onnx decoder-epoch-99-avg-1.onnx joiner-epoch-99-avg-1.int8.onnx tokens.txt)
# GNU coreutils and BusyBox both accept -c. Long options differ.
verify_files() {
  sha256sum -c "$@" >/dev/null
}

# A link below our installation root can point at another project's weights.
# Check before changing any files, including during partial upgrades.
check_directories() {
  local dir
  for dir in "$@"; do
    if [[ -L "$dir" ]]; then
      echo "Kotovox installation directory is a symbolic link. Nothing changed ($dir)." >&2
      exit 1
    fi
  done
}

# These are the exact files installed for the retired comparisons. A partial
# upgrade must leave unrelated models, edited tokenizers and symlinks alone.
retire_comparisons() {
  local dir="$own/voice" hash name
  [[ -d "$dir" && ! -L "$dir" ]] || return 0
  while read -r hash name; do
    if [[ "$name" == qwen/* && -L "$dir/qwen" ]]; then continue; fi
    if [[ "$name" == qwen/tokenizer/* && -L "$dir/qwen/tokenizer" ]]; then continue; fi
    if [[ -f "$dir/$name" && -O "$dir/$name" && ! -L "$dir/$name" ]] &&
        (cd "$dir" && echo "$hash  $name" | verify_files 2>/dev/null); then
      unlink -- "$dir/$name"
    fi
  done <<'FILES'
f87a38025a5fdd1e4e9591f6a44bb81295097ce0b80df6f4ab9f44e52c64ca5f  bpe.model
a3992da399b29bc6ffc40669757408bfe0ac69159456be0ebd581725a749d5a5  bpe.vocab
d22dc4423e0940e49884e903d2ea2f7e5567c14fc1aed97e4e26d6b8f208ef9e  qwen/conv_frontend.onnx
60748d3e6744a57c9c91e1b17424a6c2990567e8adceb0783940c03ed98fa9d9  qwen/encoder.int8.onnx
4f6885be5959ae26af3089d38ee7972c5fafbeeb1cf8d5e76eab6d8b61ca5771  qwen/decoder.int8.onnx
8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5  qwen/tokenizer/merges.txt
4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c  qwen/tokenizer/tokenizer_config.json
ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910  qwen/tokenizer/vocab.json
FILES
  if [[ ! -L "$dir/qwen" ]]; then
    rmdir "$dir/qwen/tokenizer" "$dir/qwen" 2>/dev/null || true
  fi
}

if [[ "${1:-}" == --uninstall ]]; then
  check_directories "$lib" "$own" "$own/voice"
  rm -f "$addon" "$method" "$bin/kotovox" "$bin/kotovox-voice" "$lib/libkotovox.so"
  rm -f "$own/voice/verbatim" "$own/zh.kvd" "$own/typing.gguf"
  retire_comparisons
  for file in "${voice_files[@]}"; do rm -f "$own/voice/$file"; done
  rmdir "$own/voice" "$own" "$lib" 2>/dev/null || true
  echo "Removed. Settings and remembered choices stay in ~/.config/kotovox and ~/.local/state/kotovox."
  echo "The loaded add-on will be released when Fcitx next exits."
  exit
fi

voice=false
case "${1:-}" in
  --voice|--voice-verbatim|--build-only) voice=true ;;
  --no-voice) ;;
  '')
    if [[ -x "$bin/kotovox-voice" ]]; then
      voice=true
    fi ;;
  *) usage ;;
esac
if [[ ${1:-} != --build-only ]]; then
  check_directories "$lib" "$own"
  if $voice; then
    check_directories "$own/voice"
  fi
fi

if $packaged; then
  if [[ ${1:-} == --build-only ]]; then
    echo "The package has nothing to build. Use a source checkout." >&2
    exit 2
  fi
  tools=(fcitx5 curl tar gzip sha256sum)
  if $voice; then tools+=(bzip2); fi
else
  tools=(cargo c++ pkg-config sha256sum)
fi
for tool in "${tools[@]}"; do
  command -v "$tool" >/dev/null || { echo "Please install '$tool' first." >&2; exit 1; }
done
# The oldest Fcitx that the hosted package check runs. data/addon.conf repeats it.
oldest=5.1.12
if $packaged; then
  fcitx="$(fcitx5 --version)"
  if [[ "$(printf '%s\n' "$oldest" "$fcitx" | sort -V | head -n 1)" != "$oldest" ]]; then
    echo "Kotovox needs Fcitx $oldest or newer. This system has $fcitx." >&2
    exit 1
  fi
  programs=(bin/kotovox bin/libkotovox.so)
  if $voice; then programs+=(bin/kotovox-voice); fi
  # Name missing system libraries before any file changes.
  if missing="$(ldd "${programs[@]}" 2>&1 | grep 'not found')"; then
    echo "This system lacks libraries the package needs:" >&2
    echo "$missing" >&2
    exit 1
  fi
else
  if ! pkg-config --exists "Fcitx5Core >= $oldest" Fcitx5Utils; then
    echo "Please install the Fcitx $oldest+ development files:" >&2
    echo "  Arch: fcitx5    Fedora: fcitx5-devel    Debian, Ubuntu: libfcitx5core-dev fcitx5-modules-dev" >&2
    exit 1
  fi
  if $voice && ! pkg-config --exists alsa; then
    echo "Voice needs the ALSA development files. Use --no-voice for typing only." >&2
    echo "  Arch: alsa-lib    Fedora: alsa-lib-devel    Debian, Ubuntu: libasound2-dev" >&2
    exit 1
  fi
fi

stage="$own"
if [[ ${1:-} == --build-only ]]; then stage="${TMPDIR:-/tmp}"; fi
mkdir -p "$stage"
work="$(mktemp -d "$stage/.install.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT

# get URL SHA256 FILE: downloads once and checks the content.
get() {
  if [[ -n ${KOTOVOX_CACHE_DIR:-} ]]; then
    cp -- "$KOTOVOX_CACHE_DIR/$2" "$work/part"
  else
    curl -q -fL --proto '=https' --retry 3 --connect-timeout 30 --progress-bar -o "$work/part" "$1"
  fi
  (cd "$work" && echo "$2  part" | verify_files)
  # A hard link keeps the old inode available until the atomic rename.
  # Never follow a symlink or reuse an existing backup name.
  if [[ -e "$3" || -L "$3" ]]; then
    local n=1
    while [[ -e "$3.~$n~" || -L "$3.~$n~" ]]; do n=$((n + 1)); done
    ln -T "$3" "$3.~$n~"
  fi
  mv -fT "$work/part" "$3"
}

# Publish binaries by rename so active processes can keep using their files.
publish() {
  local tmp
  # Keep an already loaded copy current on a no-op install.
  if [[ -f "$3" && ! -L "$3" && -O "$3" && $(stat -c %a -- "$3") == "$1" ]] &&
      cmp -s -- "$2" "$3" 2>/dev/null; then
    return
  fi
  tmp="$(mktemp "$3.XXXXXXXX")"
  if ! install -m"$1" "$2" "$tmp" || ! mv -fT "$tmp" "$3"; then
    rm -f "$tmp"
    return 1
  fi
}

if ! $packaged; then
  crates=(-p kotovox-cli -p kotovox-fcitx)
  if $voice; then crates+=(-p kotovox-voice); fi
  # Cargo caches the optional X11 probe. Include package changes between installs.
  if ! versions="$(pkg-config --exists Fcitx5Module xcb && pkg-config --modversion Fcitx5Module xcb)"; then
    versions=none
  fi
  export KOTOVOX_XCB_VERSIONS="${versions//$'\n'/,}"
  # Both executables can report their own revision. An archive can build without Git.
  export KOTOVOX_REVISION=
  if [[ -e .git ]] && revision="$(git rev-parse --short=12 HEAD 2>/dev/null)"; then
    if ! git diff --quiet HEAD --; then revision+=-modified; fi
    KOTOVOX_REVISION="$revision"
  fi
  cargo build --release --locked --target-dir "${CARGO_TARGET_DIR:-target}" "${crates[@]}"
fi
if [[ ${1:-} == --build-only ]]; then exit 0; fi

mkdir -p "$own" "$lib" "$bin" "$(dirname "$addon")" "$(dirname "$method")"

typing=4d68a16691aa8b848fe0927018da66efdcc1a8f5cb4c2eacddf94f312d34dd0a
if [[ ! -f "$own/typing.gguf" ]] || ! (cd "$own" && echo "$typing  typing.gguf" | verify_files 2>/dev/null); then
  echo "Typing model (81 MB)"
  get "https://huggingface.co/tsubaki39/Evil-1/resolve/47ea4da59a25a28e635403b5239cd79293907115/evil-1.q8_0.gguf" \
    "$typing" "$own/typing.gguf"
fi

echo "Dictionary"
ice=1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9
if [[ ! -f "$own/zh.kvd" || data/tech.txt -nt "$own/zh.kvd" ]] ||
    ! KOTOVOX_DATA="$own" "$release/kotovox" convert </dev/null; then
  get "https://codeload.github.com/iDvel/rime-ice/tar.gz/$ice" \
    ad55a020d6de3d3a4cd26fa4411b6c7d546865a14d952f14f1c848e77c71d672 "$work/ice.tgz"
  tar -xzf "$work/ice.tgz" -C "$work"
  dicts="$work/rime-ice-$ice"
  "$release/kotovox" dict "$own/zh.kvd" \
    --pinyin "$dicts/cn_dicts/8105.dict.yaml" --pinyin "$dicts/cn_dicts/base.dict.yaml" \
    --pinyin "$dicts/cn_dicts/ext.dict.yaml" --pinyin "$dicts/cn_dicts/others.dict.yaml" \
    --pinyin "$dicts/cn_dicts/41448.dict.yaml" \
    --latin "$dicts/en_dicts/en.dict.yaml" --latin "$dicts/en_dicts/en_ext.dict.yaml" \
    --tech data/tech.txt
fi

if $voice; then
  mkdir -p "$own/voice"
  # Hash the ordered list of member digests so an incomplete installation
  # cannot pass simply because the tokens file exists.
  members=d2775eaf498dcb22c2e122e9008182af8528af75263c2817db1690b2e3a5a394
  check_voice() {
    (cd "$1" && sha256sum "${voice_files[@]}" | sha256sum | grep -q "^$members ")
  }
  if ! check_voice "$own/voice" 2>/dev/null; then
    echo "Voice model (136 MB)"
    name=sherpa-onnx-x-asr-zipformer-transducer-zh-en-punct-int8-2026-06-03
    get "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/$name.tar.bz2" \
      5d02c36d7b44e886b7c8f0d8e051f8713acab96c264bb6ef9e718be39a6a2224 "$work/voice.tar.bz2"
    mkdir "$work/voice"
    tar -xjf "$work/voice.tar.bz2" -C "$work/voice" --strip-components=1
    check_voice "$work/voice"
    for file in "${voice_files[@]}"; do
      if ! cmp -s "$work/voice/$file" "$own/voice/$file"; then
        mv -fT "$work/voice/$file" "$own/voice/$file"
      fi
    done
  fi
  printf 'verbatim\n' > "$work/verbatim"
  publish 644 "$work/verbatim" "$own/voice/verbatim"
  publish 755 "$release/kotovox-voice" "$bin/kotovox-voice"
  retire_comparisons
fi

publish 755 "$release/kotovox" "$bin/kotovox"
publish 755 "$release/libkotovox.so" "$lib/libkotovox.so"
manifests=crates/kotovox-fcitx/data
if $packaged; then manifests=data; fi
while IFS= read -r line || [[ -n $line ]]; do
  if [[ $line == Library=* ]]; then line="Library=$lib/libkotovox"; fi
  printf '%s\n' "$line"
done <"$manifests/addon.conf" >"$work/addon.conf"
publish 644 "$work/addon.conf" "$addon"
publish 644 "$manifests/inputmethod.conf" "$method"

echo
if ! $voice && [[ ! -x "$bin/kotovox-voice" ]]; then
  echo "Typing installed. To add dictation later, run ./install.sh --voice."
fi
echo "See README.md to refresh Fcitx and add Kotovox with fcitx5-configtool."
echo "Check the running session with $bin/kotovox status."
