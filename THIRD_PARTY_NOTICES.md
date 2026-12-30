# Third-party notices

Kotovox is Copyright (C) 2026 rexllz and licensed under [GPL-3.0-only](LICENSE). This source tree includes
the project's own [technical spellings](data/tech.txt) and [small test examples](docs/benchmarks.md).
It does not bundle model weights, the compiled dictionary, third-party source trees,
external benchmark suites or recordings. Acknowledgments describe each project's
contribution and do not imply sponsorship.

## Materials obtained separately

[install.sh](install.sh) records download locations, revisions and checksums.
Typing uses Evil-1 and selected Rime Ice dictionaries. Optional `--voice`
adds X-ASR. The following materials retain their respective licenses.

| Material and credit | What the installer does | Upstream terms |
|---|---|---|
| [Evil-1 by tsubaki39](https://huggingface.co/tsubaki39/Evil-1/tree/47ea4da59a25a28e635403b5239cd79293907115) | Installs the unmodified `evil-1.q8_0.gguf` file under the local name `typing.gguf`. | [Model card](https://huggingface.co/tsubaki39/Evil-1/blob/47ea4da59a25a28e635403b5239cd79293907115/README.md) · [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) |
| [Rime Ice (雾凇拼音) by iDvel and contributors](https://github.com/iDvel/rime-ice/tree/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9) | Compiles selected Pinyin and English dictionaries with Kotovox's technical spellings into `zh.kvd` locally. This changes representation and selection. | [Upstream GPLv3](https://github.com/iDvel/rime-ice/blob/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/LICENSE) · [Source notes](https://github.com/iDvel/rime-ice/blob/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/README.md) |
| [X-ASR by Gilgamesh-J and contributors](https://github.com/Gilgamesh-J/X-ASR), [ONNX export by k2-fsa](https://github.com/k2-fsa/sherpa/blob/master/docs/source/onnx/x-asr/index.rst) | Optional. Installs the offline zh-en punctuated int8 export dated 2026-06-03. | [Model card](https://huggingface.co/GilgameshWind/X-ASR-zh-en) · [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) |

The Rime Ice inputs are `cn_dicts/{8105,base,ext,others,41448}.dict.yaml` and
`en_dicts/{en,en_ext}.dict.yaml`. For example, the
[base dictionary](https://github.com/iDvel/rime-ice/blob/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/cn_dicts/base.dict.yaml)
credits THUOCL and several other sources. The
[character list](https://github.com/iDvel/rime-ice/blob/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/cn_dicts/41448.dict.yaml)
credits Unihan and pinyin-data. The
[English dictionary](https://github.com/iDvel/rime-ice/blob/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/en_dicts/en.dict.yaml)
credits google-10000-english and rime-melt. Review all seven headers and their
sources separately before redistributing a compiled dictionary.

## Software used to build or run Kotovox

| Component | Role | Upstream terms |
|---|---|---|
| [Fcitx 5 by CSSlayer and contributors](https://github.com/fcitx/fcitx5) | Linux input framework. The add-on links to the system libraries. | [LGPL-2.1-or-later for the core and utilities](https://github.com/fcitx/fcitx5/tree/master/LICENSES) |
| [memmap2](https://github.com/RazrFalcon/memmap2-rs) | Memory mapping for dictionaries and language models | [MIT OR Apache-2.0](https://crates.io/crates/memmap2) |
| [cc-rs](https://github.com/rust-lang/cc-rs) | Compiles the C++ Fcitx interface at build time | [MIT OR Apache-2.0](https://crates.io/crates/cc) |
| [CPAL by RustAudio contributors](https://github.com/RustAudio/cpal) | Microphone capture, using the system ALSA library on Linux | [Apache-2.0](https://crates.io/crates/cpal) |
| [libxcb](https://xcb.freedesktop.org/) | Optional X11 placement check via the Fcitx XCB module | [X11](https://archlinux.org/packages/extra/x86_64/libxcb/), see the installed libxcb `COPYING` file |
| [rten by Robert Knight and contributors](https://github.com/robertknight/rten) | Rust tensor operations and local speech model inference | [MIT OR Apache-2.0](https://crates.io/crates/rten) |
| [serde_json](https://crates.io/crates/serde_json), [sha2](https://crates.io/crates/sha2) | JSON, file integrity and local sample matching | MIT OR Apache-2.0, see the linked package notices |

[Cargo.lock](Cargo.lock) pins the Rust dependency graph. This table identifies the
main components and does not replace a complete notice bundle for a particular
binary distribution.

## Derived code (GPL-3.0-only §5 notice)

Portions of Kotovox's Rust typing decoder — specifically the lattice structures in
`crates/kotovox-core/src/lattice.rs`, the log-space score combination and beam search
in `crates/kotovox-core/src/search.rs`, and the base spelling-cost weights in
`crates/kotovox-core/src/scheme.rs` — are ported to Rust and modified (2026) from
[Fcitx5 Nuiro](https://github.com/tsubaki39/fcitx5-nuiro) by **tsubaki39**
([GPL-3.0-only](https://github.com/tsubaki39/fcitx5-nuiro/blob/main/LICENSE)).
Kotovox modifies and extends that core with position-based competing Latin-word search,
incremental replay, a standalone Rust GGUF language-model runner (`kotovox-lm`), offline
speech decoding (`kotovox-speech`, `kotovox-voice`), two-way typing/dictation learning
and its own Fcitx 5 bridge (`kotovox-fcitx`). Neither Nuiro's C++ library nor `ggml` is
linked into Kotovox. In accordance with GPL-3.0-only §5, the entire Kotovox source work
is released under [GPL-3.0-only](LICENSE).

## Design and evaluation references

[ggml](https://github.com/ggml-org/ggml)
([MIT](https://github.com/ggml-org/ggml/blob/master/LICENSE)) was the quantization
reference used to verify the standalone Rust CPU implementation. `ggml` is not linked
into the typing engine.

The [speech measurements](docs/benchmarks.md#speech) use recordings from
[FLEURS](https://huggingface.co/datasets/google/fleurs) and
[ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND), and synthetic voices of
[ZipVoice](https://github.com/k2-fsa/ZipVoice) and
[Kokoro](https://huggingface.co/hexgrad/Kokoro-82M). Each has its own terms, and none of it is
included here or used at run time.

The [environmental sound checks](docs/benchmarks.md#sustained-noises) use
[ESC-10](https://github.com/karolpiczak/ESC-50#license), the CC BY subset
of ESC-50 by Karol J. Piczak and the Freesound contributors. See the [credits for individual recordings](https://github.com/karolpiczak/ESC-50/blob/33c8ce9eb2cf0b1c2f8bcf322eb349b6be34dbb6/LICENSE).
Only aggregate measurements appear here.

The [earlier voice comparisons](docs/benchmarks.md#comparing-linux-speech-engines)
used [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx/tree/v2.0.4),
[ONNX Runtime](https://github.com/microsoft/onnxruntime),
[Qwen3-ASR](https://huggingface.co/Qwen/Qwen3-ASR-0.6B) and
[Qwen3-1.7B](https://huggingface.co/Qwen/Qwen3-1.7B). These components
are no longer installed or downloaded. The X-ASR weights still use k2-fsa's ONNX export.

[Chime](https://github.com/tyrchen/chime) and [Tensa](https://github.com/tyrchen/tensa)
are design references only and use project-specific terms. Kotovox does not download,
bundle or load any Chime or Tensa code, datasets, weights, adapters or benchmark fixtures.
See [Research](docs/research.md) for the ideas compared.

## Before redistributing

- For Kotovox binaries, follow [GPLv3](LICENSE), including applicable corresponding
  source obligations. Identify the exact revision, local modifications and build scripts.
- If you distribute weights or a compiled dictionary, review each upstream source,
  applicable attribution, change notices, share-alike and source requirements separately.
  A filename change does not change the license. For Evil-1, retain creator credit,
  the original source and license links, and indicate any modifications.
- For Rust dependencies, collect the actual licenses, copyright and NOTICE files for the
  versions shipped. Check compound expressions too. For example, the locked
  [unicode-ident](https://crates.io/crates/unicode-ident/1.0.27) declares
  `(MIT OR Apache-2.0) AND Unicode-3.0`.
- Product names in the technical word list identify spellings users might type.
  They belong to their respective owners.
