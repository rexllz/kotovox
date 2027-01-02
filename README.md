<h1 align="center"><img src="docs/images/kotovox.svg" alt="Kotovox" width="100%"></h1>

<p align="center"><b>Type or speak. Each learns from the other, fully offline.</b></p>

<p align="center">
  <a href="#install"><img src="docs/images/badges/linux.svg" alt="Linux · Fcitx 5"></a>
  <a href="docs/guide.md#verbatim-dictation"><img src="docs/images/badges/voice.svg" alt="Voice · Offline"></a>
  <a href="#license"><img src="docs/images/badges/source.svg" alt="License · GPL-3.0-only"></a>
  <a href="#what-has-been-measured"><img src="docs/images/badges/status.svg" alt="Status · Developer preview"></a>
</p>

<p align="center">
  <a href="README.zh.md">简体中文</a> ·
  <a href="https://rexllz.github.io/kotovox/">See examples</a> ·
  <a href="#install">Install</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="#what-has-been-measured">Benchmarks</a> ·
  <a href="#development">Contribute</a> ·
  <a href="#acknowledgments">Credits</a>
</p>

An input method with offline voice input for people who write Chinese and English on Linux. Type Pinyin and English in one go, or hold <kbd>Right Alt</kbd> and speak into the same field.

![Typing yongrustxieapi. The candidate window offers 用Rust写API as the first choice](docs/images/typing-mixed.png)

![Dictation at real speed. The preview grows while the recording plays and ends as 昨天是Monday，today is礼拜二，the day after tomorrow是星期三。](site/dictation.webp)

Both are recordings of version 0.1.0 without personal words. Everything runs offline on your processor, with no graphics card, account or cloud service. Two small models do the work: **Evil-1**, a language model that turns Pinyin into sentences, and **X-ASR**, a speech recognition model for the optional dictation. Typing and speech share the same vocabulary and context.

### Typing and dictation learn from each other

Most setups add a separate speech tool that passes its text to the input method through the clipboard, and the two vocabularies know nothing of each other. Kotovox runs typing and dictation inside the same Fcitx 5 engine:

| Direction | How it works in practice |
|---|---|
| **Typing helps dictation** | Project names and English terms you type, or already wrote in the line, join the shared vocabulary. That helps X-ASR and Evil-1 recognize them when you speak. |
| **You speak in the same field** | Hold <kbd>Right Alt</kbd> to dictate directly into the same text box, without the clipboard. The Evil-1 typing model scores X-ASR speech candidates against your surrounding sentence. |
| **Fix it once, and both remember** | Fix a misheard word like `code box` → **Kotovox** and press <kbd>Enter</kbd>. When the app exposes the edit, both typing and future dictation learn which spelling fits each context. |

| Type this | Example result |
|---|---|
| `yongrustxieapi` + <kbd>Space</kbd> | 用**Rust**写**API** |
| `niaho` + <kbd>Space</kbd> | 你好 |
| `woquxi'an` + <kbd>Space</kbd> | 我去西安 |
| `NewProject` + <kbd>Enter</kbd> | NewProject |

The first row uses only lowercase letters. Kotovox restores the case of Rust and API. In the last row, Enter keeps the spelling you typed.

## Why Kotovox

- **One engine instead of two separate tools.** Typing and voice live in one Fcitx 5 add-on, sharing one Evil-1 model, one personal word list and the active field context — no separate dictation app or clipboard workaround.
- **Keep the spelling you already used.** With `现在我们使用 AxonPing，` before
  the cursor, type `dakaiaxonping` to get 打开**AxonPing**. Kotovox can pick up the
  capital letters from the field, even with an empty personal dictionary.
- **It knows the names on your computer.** When you start to speak, Kotovox looks up the names of your
  applications, running programs and Git projects up to two levels below your home folder, and listens
  for them. There is nothing to set up. It reads names only and does not store the list. For typing,
  `kotovox words --scan FOLDER` suggests names from a project, and you choose what to keep.
- **Fix one word without retyping the sentence.** Press <kbd>Page Down</kbd>
  to look for another complete reading, then <kbd>Space</kbd> to select it.
  [See 烂 change to 蓝 in the candidate window](docs/guide.md#choosing-another-reading-of-a-sentence).
- **Say it in your own words.** Optional dictation previews text as you speak.
  Release <kbd>Right Alt</kbd> to insert it through Fcitx, or press <kbd>Esc</kbd>
  to cancel. Verbatim mode keeps recognized repetitions and changes of mind.
- **Install only what you use.** The Rust decoder runs inside Fcitx 5.
  Speech runs in a separate process that exits after five idle minutes.
  Dictation does not use the clipboard.

**Smaller things that help every day**

- <kbd>Ctrl</kbd> + <kbd>Delete</kbd> forgets a highlighted word that was learned wrong.
- With `96kHz` already in the text, saying 九十六千赫兹 can write `96kHz` again. [How units work](docs/guide.md#how-dictation-learns)
- `niaho` still gives 你好 first. Southern accents can treat zh and z, sh and s, n and l and more as the same.
- `kotovox-voice --file talk.wav` prints what is said in a recording.
- One text file holds your own names and corrections, for typing and voice.
- Choose 3 to 9 candidates per page, any Fcitx theme, Chinese punctuation, and spaces between Chinese and English.
- Fields marked as sensitive get no conversion, no dictation and no learning.

[All keys and settings](docs/guide.md)

### Models and engine

- **Two small models.** [Evil-1](https://huggingface.co/tsubaki39/Evil-1) by tsubaki39 has 76 million parameters and takes 81 MB. It judges which sentence fits what you already wrote. [X-ASR](https://github.com/Gilgamesh-J/X-ASR) by Gilgamesh-J hears Chinese and English in one sentence, in 175 MB. For dictation, [both score every guess](docs/design.md#hearing-and-understanding-at-the-same-time).
- **A Rust engine for typing.** It keeps what earlier keys led to and calculates only the new one, in [about 1.5 ms at the median](docs/benchmarks.md#results-on-one-machine). Versions for AVX-512, AVX2 and other processors give the same result.
- **Quick under load.** Threads take over the work of one that is held up. With four other threads calculating, 95 of 100 conversions finish within 13.5 ms, [down from about 70](docs/benchmarks.md#comparing-the-same-work-under-contention).

## Install

**On an x86-64 PC** you need a working Fcitx 5.1.12 or newer, as in Debian 13,
Ubuntu 26.04, Fedora 43 and Arch Linux. New to Fcitx 5? [Set it up first](https://fcitx-im.org/wiki/Setup_Fcitx_5).
Nothing has to be compiled:

```sh
curl -LO https://github.com/rexllz/kotovox/releases/download/v0.1.0/kotovox-0.1.0-linux-x86_64.tar.gz
tar -xzf kotovox-0.1.0-linux-x86_64.tar.gz
cd kotovox-0.1.0-linux-x86_64
./install.sh
~/.local/bin/kotovox convert niaho zhegefunctionyouwenti
```

Look for **你好** and **这个function有问题** as the first candidates.
For dictation, use `./install.sh --voice` in place of `./install.sh` or run
it later. The installer runs as your user, checks downloaded assets against
pinned SHA-256 digests and leaves your input group and running Fcitx session alone.

1. Let Fcitx discover the add-on at its next start, or refresh a running session
   with `gdbus` if available.

   ```sh
   gdbus call --session --dest org.fcitx.Fcitx5 --object-path /controller \
     --method org.fcitx.Fcitx.Controller1.Refresh
   ```

2. Open `fcitx5-configtool`, add **Kotovox** to your group alongside your
   existing keyboard and apply. Select it in the input menu or run
   `fcitx5-remote -s kotovox`.
3. Run `~/.local/bin/kotovox status` to check the loaded plugin. In a text
   editor, type `niaho` and press <kbd>Space</kbd>. With voice installed,
   hold <kbd>Right Alt</kbd>, speak and release in the same field.

**To remove it**, switch to another keyboard, remove Kotovox from the group
and run `./install.sh --uninstall`. This keeps your settings and personal data.
[Upgrades and removal](docs/guide.md#voice-updates-and-removal) ·
[GTK 3 and X11 troubleshooting](docs/guide.md#gtk-3-and-x11-input)

- **Typing, ~101 MiB.** `./install.sh` installs Pinyin, English, Evil-1 and the Rime Ice dictionary.
- **Typing and voice, ~273 MiB total.** `./install.sh --voice` adds X-ASR dictation.
  Both sizes exclude your personal data.

### Arch Linux package

To let pacman manage Kotovox with typing and voice, build a package:

```sh
sudo pacman -S --needed git base-devel
git clone --depth 1 https://github.com/rexllz/kotovox.git
cd kotovox/packaging/arch
makepkg -si
```

[The recipe](packaging/arch/PKGBUILD) compiles the released version as your user, runs its tests and then asks for your password to install it.
It downloads about 230 MB of models and dictionaries. If you used `./install.sh` before, run `./install.sh --uninstall` first, because the copy
in your home folder is used before the package. Then go on with step 1 above and run
`kotovox` in place of `~/.local/bin/kotovox`. To remove the package, take Kotovox out of
your input group and run `sudo pacman -R kotovox`.

### Build from source

You need Git, Rust 1.90+, a C++20 compiler, `pkg-config` and Fcitx 5.1.12+ development
files. Voice needs Rust 1.94+ and ALSA development files. If the packaged Rust is older,
get it from [rustup.rs](https://rustup.rs).

| System | Packages, including those for voice |
|---|---|
| Arch Linux, CachyOS | `sudo pacman -S --needed git gcc pkgconf fcitx5 fcitx5-configtool alsa-lib` |
| Fedora 43 or newer | `sudo dnf install git gcc-c++ pkgconf fcitx5-devel fcitx5-configtool alsa-lib-devel bzip2` |
| Debian 13, Ubuntu 26.04 or newer | `sudo apt install git curl g++ pkg-config fcitx5 fcitx5-config-qt libfcitx5core-dev fcitx5-modules-dev libasound2-dev bzip2` |

```sh
git clone https://github.com/rexllz/kotovox.git
cd kotovox
./install.sh
```

## What the next sentence can use

Suppose dictation writes `code box` when you mean the project **Kotovox**.
Edit the word in place and press <kbd>Enter</kbd>. If you later mean the two
English words, you can correct it back. When the application exposes both
edits, Kotovox can learn a preference for each context.

| Before the word | Possible choice after learning both uses |
|---|---|
| 今天启动 | **Kotovox** |
| 这两个单词是 | **code box** |

These are [controlled decoding examples](docs/benchmarks.md#choosing-between-a-name-and-the-literal-words).
The same sound can lead to different choices. Actual speech can still be
misheard. Both base models keep their original weights.

### Privacy and controls

- **Recent topic.** Up to eight turns in memory. Expires after ten minutes or a field change.
- **Spelling preferences.** On. Selected words, names and confirmed corrections can persist locally in plaintext. <kbd>Ctrl</kbd> + <kbd>Delete</kbd> forgets a highlighted learned choice.
- **Pronunciation templates.** Off. Optional word-level sound features can help break close ties.
- **Dictation and edit samples.** Off. Saving edited snippets also requires recording capture. Both share a 256 MiB local archive limit.

The helper can also use local application, process and Git project names.
Check the three opt-ins with `~/.local/bin/kotovox-voice --status`.
Fields marked sensitive bypass conversion, dictation and learning.
On X11, XIM uses only public vocabulary and disables learning and sampling,
but password flags can be missing. **Switch to a direct keyboard layout for
secrets in unmarked fields.**

[How dictation learns](docs/guide.md#how-dictation-learns) ·
[Clear local data](docs/guide.md#privacy-and-local-files) · [Security boundaries](docs/security.md)

## What has been measured

**Developer preview.** Tested on CachyOS with niri, Wayland and Fcitx 5.1.25.
An isolated Alpine Linux 3.25 environment on the same machine also passed
offline installation, upgrades, removal and a scaled GTK 3 XIM replay.
The following checks use different workloads. They do not predict accuracy
for a new speaker or latency on another computer.

- **[Project names](docs/benchmarks.md#project-names).** With the name in preceding text, all 12 invented names kept their capitalization on the first candidate. Without that context or saved spellings, none did.
- **[Typing latency](docs/benchmarks.md#comparing-the-same-work-under-contention).** 862 conversions per run on four cores. 95 of 100 took less than **4.09 ms** without competing threads and **13.28–13.45 ms** with four. The latter exceeds the 10 ms goal. Drawing is excluded.
- **[Speech rate](docs/benchmarks.md#speech-rate-and-pauses).** Across 2,606 Chinese-only clips from 18 speakers, character error was **5.71%** overall and **7.16%** for the 294 clips at six or more characters per second.
- **[Joined speech](docs/benchmarks.md#short-clips-and-joined-speech).** For 61 test recordings, final decoding took **173 ms** at the median and **342 ms** at P95. [Time to paint](docs/benchmarks.md#release-to-application-drawing) is measured separately.

**Context can also carry mistakes forward.** In an [earlier continuous replay](docs/benchmarks.md#carrying-mistakes-into-the-next-turn),
reusing previous transcripts lowered the character error rate from 8.38% to
8.27% on 2,471 clips. In a separate 222-clip test, exact term matches fell
from 9/14 to 6/14. [Pronunciation templates](docs/benchmarks.md#spelling-without-an-active-topic)
changed no final text in a 5,067-clip check.

[Run the typing checks](docs/benchmarks.md#run-locally) · [Evaluate speech](docs/benchmarks.md#speech) · [Test mixed-language conversations](docs/benchmarks.md#mixed-language-conversations)

## Development

Start with [the architecture](docs/design.md), [extension points](docs/extending.md)
and [contribution guide](CONTRIBUTING.md). A small portable test run needs no
models, microphone or desktop session.

```sh
cargo test --locked -p kotovox-core -p kotovox-lm -p kotovox-cli
```

[Report an input problem](https://github.com/rexllz/kotovox/issues/new?template=bug_report.md)
in English or Chinese using invented text. Keep private recordings and personal
vocabulary out of issues. For security concerns, follow [private reporting](SECURITY.md).

## Acknowledgments

Kotovox builds on work by others:

- [Fcitx5 Nuiro](https://github.com/tsubaki39/fcitx5-nuiro) and the
  [Evil-1](https://huggingface.co/tsubaki39/Evil-1) model by tsubaki39. Parts of the
  typing decoder are ported from Nuiro.
- [Rime Ice](https://github.com/iDvel/rime-ice) dictionaries and [Fcitx 5](https://github.com/fcitx/fcitx5).
- For dictation, [X-ASR](https://github.com/Gilgamesh-J/X-ASR) in the
  [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) export by k2-fsa, run by [rten](https://github.com/robertknight/rten).

## License

Copyright (C) 2026 rexllz. Kotovox source is available under [GPL-3.0-only](LICENSE).
Parts [derived from Fcitx5 Nuiro](THIRD_PARTY_NOTICES.md#derived-code-gpl-30-only-5-notice)
also carry its author's copyright. External models,
dictionaries, libraries and reference projects retain their own terms.
Read the [third-party notices](THIRD_PARTY_NOTICES.md) before redistributing a build.

If you build on it, please credit it with a link:

```md
Based on [Kotovox](https://github.com/rexllz/kotovox) by rexllz
```
