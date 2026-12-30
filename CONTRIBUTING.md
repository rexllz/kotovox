# Contributing to kotovox

Read [the design](docs/design.md) and [what a change must keep](#what-a-change-must-keep) first. The code is
GPL-3.0-only. Keep third-party fixtures, downloaded weights and personal typing data outside
the repository. Use invented examples and small dictionaries built in tests.

## What a change must keep

- **Simple to use.** Type, then press Space. A new key, setting or mode needs a strong reason.
- **Local.** Nothing that runs after installation contains network code.
- **Small and fast.** Measure before and after. The goal is under 10 ms per key at the 95th
  percentile. Think twice before adding a dependency.
- **Typing never breaks.** Fcitx loads the library into its own process, so panics are caught
  at the C boundary. Speech stays in a separate process.
- **Private by default.** Do not log keys, candidates, context or speech. Saved samples stay
  opt-in, as described in [security boundaries](docs/security.md). The test
  `password_fields_leave_no_trace` covers fields marked as passwords.

## Where things are

| Path | What it does | Kotovox crates it uses |
|---|---|---|
| `crates/kotovox-core` | Dictionary, spelling, search, session and settings | None |
| `crates/kotovox-lm` | Runs Llama GGUF models on the CPU | `core` |
| `crates/kotovox-speech` | Runs the speech model and weighs sound against meaning | `core` |
| `crates/kotovox-voice` | Microphone and expected names, in its own process | `core`, `lm`, `speech` |
| `crates/kotovox-fcitx` | Fcitx add-on: C interface in Rust, drawing in C++ | `core`, `lm` |
| `crates/kotovox-cli` | Builds dictionaries, tries conversions and measures | `core`, `lm` |
| `data/tech.txt` | Technical words for typing and voice | |

A key press goes from `addon.cpp` through `kv_session_key` and `Session::key` to
`Converter::convert`, which builds a `Lattice` and searches it with the `LanguageModel`.
Put behavior in `Session` rather than in C++. Speech goes from `Speech::hear` through
`Recording` and `Listener` to the decoder, which uses the `Transducer` and the same
`LanguageModel`. Corrections return through `Session::note_dictation` to `Memory`.

## Code and data

- Use Rust 2024 and `cargo fmt`, with no warnings. Every `unsafe` block has a `SAFETY` comment.
- Comments explain why, in plain English. Public items have a doc comment.
- Search weights are in `lattice.rs`, `search.rs` and `scheme.rs`. Speech weights are in
  `decode.rs` and `names.rs`. Tune on a development set, report on a different test set
  and record both in [benchmarks](docs/benchmarks.md).
- Do not copy code from projects whose license does not allow it. Credit ideas in the
  [research notes](docs/research.md).
- A new model or data file needs an entry in the [third-party notices](THIRD_PARTY_NOTICES.md)
  and a pinned checksum in `install.sh`.

## Development

For the portable Rust components, no models or desktop session are required. `kotovox-speech`
needs Rust 1.94.

```sh
cargo test --locked -p kotovox-core -p kotovox-lm -p kotovox-cli -p kotovox-speech
cargo fmt --all -- --check
```

For Linux integration install the development dependencies in the [README](README.md).
`--build-only` builds the binaries without installing desktop files or models.

```sh
./install.sh --build-only
cargo test --locked --workspace
cargo test --locked --workspace --examples
cargo clippy --locked --workspace --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings -D missing-docs" cargo doc --locked --workspace --no-deps
cargo build --locked --release --workspace
bash -n install.sh
```

To try a build without installing it, point `KOTOVOX_DATA` at a directory with
`zh.kvd` and `typing.gguf`, such as an existing installation.

```sh
export KOTOVOX_DATA="$HOME/.local/share/kotovox"
target/release/kotovox convert --words /dev/null zhegefunctionyouwenti
target/release/kotovox convert --words /dev/null --context "现在我们使用 AxonPing，" dakaiaxonping
```

Look for **这个function有问题** and **打开AxonPing** as the first candidates.

The release helper must report `verbatim` for `--engine`. Tests marked as
requiring external weights are skipped by default. None of these steps needs a
microphone.

Include reproduction steps, expected and actual results, and checks run. For search
changes, compare on the same CPU with the same dictionary, model, thread count and
empty personal word list. Report first choice, first page and per-key latency. Keep
tuning and evaluation sets separate. See [benchmarks](docs/benchmarks.md) for the
method. Changes to speech recognition also need recordings without any speech, and a
look at the text itself: the error rate shows neither invented words nor
hesitations. Replay some of them with `--play`, too: `--file` hears everything at
once, and cannot show what gets lost while somebody speaks.

## Continuous integration

The [local runner](crates/kotovox-cli/examples/ci.rs) and the
[hosted checks](.github/workflows/checks.yml) use the same groups. From the repository root,
run the groups for the toolchains available on your system. The `+` selector
requires rustup. Omit it when using the corresponding distribution compiler.

```sh
cargo +1.90.0 run --locked -p kotovox-cli --example ci -- portable
cargo +1.94.0 run --locked -p kotovox-cli --example ci -- speech
cargo +stable run --locked -p kotovox-cli --example ci -- stable
cargo run --locked -p kotovox-cli --example ci -- linux
cargo run --locked --offline -p kotovox-cli --example ci -- report
```

`linux` exercises the workspace checks and the installer in build-only mode.
For the release helper it verifies the three opt-ins in a new temporary
home with an empty inherited environment. No recording is made. Restarting
sample collection must leave edit capture off and pronunciation learning
unchanged.
`report` rehearses the [private reporting procedure](SECURITY.md#rehearse-locally)
without sending a message. Set `CARGO_NET_OFFLINE=true` to keep nested Cargo
commands offline after fetching dependencies.

### Optional checks before a release

Run [actionlint](https://github.com/rhysd/actionlint) and
[zizmor](https://docs.zizmor.sh/usage/) directly on the workflow.
Use [cargo-deny](https://embarkstudios.github.io/cargo-deny/) to check the
locked Rust dependencies against the [Linux policy](ci/deny.toml). These
tools are only needed for this review.

```sh
actionlint -no-color .github/workflows/checks.yml
zizmor --offline --no-ignores --no-progress --persona=pedantic .github/workflows/checks.yml
cargo fetch --locked
cargo deny --locked --config ci/deny.toml fetch db
cargo deny --frozen --config ci/deny.toml check
```

Only the two fetch commands need network access. Record the revision of the
[RustSec database](https://github.com/RustSec/advisory-db) alongside the
commit under review. Check native libraries,
dictionaries and model terms separately.

## Source release checks

- Review every branch and tag that would become visible, including commit
  messages, authors, deleted files, large objects, issue attachments and old
  build logs. A clean working tree alone says nothing about earlier commits.
  Check that `git ls-files --cached --ignored --exclude-from=.gitignore`
  prints nothing. This catches accidentally tracked names even after
  `git add -f`. In a checkout, `portable` and `stable` also check that the
  ignore rules cover example recordings, word lists, profiles, report
  drafts and model files. These checks only examine names. Inspect the
  source archive from the actual candidate commit.
- Keep the release source-only. Model files, dictionaries, personal data and
  third-party fixtures stay out. For other packages, first review the
  [distribution checklist](THIRD_PARTY_NOTICES.md#before-redistributing).
  Resolve the actual dependencies per target and feature set. For instance,
  `cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu`
  lists package metadata for that Linux target. It can include build-only
  dependencies and does not audit non-Rust libraries.
- Confirm a private contact path for security reports is available before
  inviting reports. Keep reproduction steps synthetic and review
  [trust boundaries and local data](docs/security.md) before sharing any diagnostic output.

### Check an exported source archive

From a reviewed checkout, export a commit and build the copy outside the
repository. With dependencies already cached, run these commands in Bash.

```sh
(
set -eu
review=$(mktemp -d)
rev=$(git rev-parse HEAD)
name="kotovox-${rev:0:12}"
git archive --format=tar.gz --prefix="$name/" -o "$review/$name.tar.gz" "$rev"
tar -xzf "$review/$name.tar.gz" -C "$review"
cargo run --locked --offline -p kotovox-cli --example ci -- archive "$review/$name"
cd "$review"
sha256sum "$name.tar.gz" > SHA256SUMS
cd "$name"
export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$review/build"
unset KOTOVOX_REVISION KOTOVOX_DATA
cargo run --locked -p kotovox-cli --example ci -- linux
cargo run --locked -p kotovox-cli --example ci -- report
"$CARGO_TARGET_DIR/release/kotovox" --version
"$CARGO_TARGET_DIR/release/kotovox-voice" --version
)
```

Run the `archive` check from the trusted checkout before building the
extracted copy. On Unix it compares every file with the local HEAD
commit, allowing the export marker in `.cargo/config.toml` to expand.
It checks executable bits and rejects unexpected entries, symlinks,
hard links and missing files. Use a fresh directory with no concurrent
writers. The check assumes you created the archive from the reviewed
commit. It cannot establish that an unfamiliar archive is safe to
extract, or that the source itself is safe to publish.

Expect `archive` followed by the first 12 digits of the source commit
in both outputs, and `[verbatim]` on the voice helper.
Git expands the [export marker](https://git-scm.com/docs/gitattributes#_export_subst)
for a commit or tag. Exports of a bare tree may omit it. The marker alone
does not attest to the integrity of a
download or changes after extraction. Check the index and history in the
original repository as described above.

For a cache regression test, build a commit archive, its bare tree and
then a checkout with the same `CARGO_TARGET_DIR`. Run Cargo at each
source root so it reads that project's `.cargo/config.toml`. Only
the first build should say `archive`. The installer can set the checkout
revision explicitly. Confirm that the plugin bridge rebuilds when
switching source directories and stays fresh on a second build of
unchanged files. Extracting files again can change directory timestamps.

## Installation and behavior

For the optional offline installation test, set `KOTOVOX_CACHE_DIR` to a
directory containing the three pinned files from `install.sh` (Evil-1,
the rime-ice archive and the X-ASR archive). Name each file with its SHA-256
digest, without an extension. Use a populated Cargo cache. This test compiles
in a temporary home and removes it on completion. It loads the installed
plugin in a headless Fcitx instance with only Kotovox enabled. It needs no
running daemon, display, session bus, keyboard or microphone.

The fixture keeps a reference to a candidate list after Escape. Clicking
it must leave the next composition untouched. Clicking the current list
must still commit. It also tests loss of focus and changing a field to
password or sensitive while composing. A synthetic personal
spelling must appear in an ordinary entry and stay out of an XIM entry.
The test program also fills in for the voice helper. It checks the exact
XIM request, displays a draft through the plugin and moves focus away
while the voice key is still down. Neither the client nor Fcitx should
commit the draft. See the [two-window check](docs/benchmarks.md#losing-focus-during-dictation)
for a separate check with real speech.

To check optional X11 support, point `PKG_CONFIG_LIBDIR` at a temporary
package catalog. Clear `PKG_CONFIG_PATH`. Keep Fcitx5Core, Fcitx5Utils,
their dependencies and ALSA available. Run `./install.sh --build-only`
before and after adding Fcitx5Module, xcb and all their dependencies
to that directory. Repeat once without changes, then remove one required
X11 dependency. Reuse the same Cargo target directory. Only the two
complete configurations should link the plugin against libxcb. Check
the shared library with `readelf -d`. The repeated build should be cached.

```sh
cargo test --locked -p kotovox-cli --test install offline_install_upgrade_and_removal -- --ignored --exact
```

To exercise the plugin's Rust entry points with the actual typing dictionary
and model, point `KOTOVOX_DATA` at a trusted installation. This check uses an
empty configuration and memory. It does not connect to Fcitx, an application,
a display or a microphone.

```sh
KOTOVOX_DATA="$HOME/.local/share/kotovox" cargo test --locked --release -p kotovox-fcitx --lib \
    tests::installed_model -- --ignored
```

The speech cache check uses silent synthetic input and the installed
X-ASR weights. It verifies that clearing caches halfway through a frame or
between recordings preserves every score. It also checks mismatched outputs.

```sh
KOTOVOX_DATA="$HOME/.local/share/kotovox" cargo test --locked --release -p kotovox-speech \
    transducer::tests::evicting_a_prediction_mid_frame_preserves_all_scores -- --ignored --exact
```

- Test a fresh install, a second install, a missing data file and removal in a disposable home.
  Confirm a fresh default install has no voice files. Add speech with
  `--voice`, then repeat with `--voice` and `--voice-verbatim`. Check
  `--engine`, `--status`, `--samples status`, `--edits status` and
  `--learn status`. Expect verbatim mode and three disabled switches. Verify
  that a plain upgrade restores missing X-ASR files and `--no-voice` leaves the
  helper untouched.
  Keep the original Cargo and Rustup paths if changing `HOME`. Use separate XDG directories and
  `dbus-run-session` for fcitx5 tests. Never replace the user's running input method for testing.
- Type `niaho` and press Space. Check for `你好`. Try `xi'an`, mixed text, paging, undo,
  cancellation and deletion of a learned choice. Switch the field to sensitive while composing.
  No preedit or remembered choice should survive that transition.
- Test press, release, cancel, rapid restart, focus loss and microphone failure. Use
  `kotovox-voice --play sample.wav` to exercise the protocol without opening a device.
- In an isolated input field, compare the same clip with and without a name in
  the preceding text. Correct a mishearing and submit, once in a field that reports its
  text and once in one that does not, like a terminal. Check another
  field, reopen the test session, then forget the name with Ctrl+Delete. Include
  a similar ordinary phrase in the [speech checks](docs/benchmarks.md#speech).
- Use [stock speech checks](docs/benchmarks.md#speech) for an unpersonalized
  baseline. Include explicit no-speech controls, exact technical names and
  examples where the ordinary spelling should win. Separately time live release
  to application insertion. File decode time excludes microphone and display.
- Include the [scaled embedded field](docs/benchmarks.md#embedded-xim-candidates)
  and a normal field when changing Fcitx placement. Test at multiple scales.
- Check [third-party notices](THIRD_PARTY_NOTICES.md) and artifact checksums before distribution.
  Do not publish private reports, speech recordings or benchmark output.
