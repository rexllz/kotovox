# Using Kotovox

[Install](../README.md#install) · [简体中文](guide.zh.md) · [Keyboard](#everyday-use) · [Voice modes](#voice-updates-and-removal) · [Learning](#how-dictation-learns) · [Privacy](#privacy-and-local-files) · [X11](#gtk-3-and-x11-input)

Run installer commands from the repository root. The examples assume
`~/.local/bin` is on your PATH. Use the full path if needed.

## Everyday use

| Key | Action |
|---|---|
| Space or `1`–`5` | Choose the highlighted candidate or a numbered choice on the current page |
| Enter | Insert your letters literally. A new word can be remembered. |
| Esc | Discard the composition or cancel recording |
| Backspace | Delete a letter or undo a partial choice |
| Tab, ←, → | Move the highlight |
| Page Up, Page Down, `Alt+[`, `Alt+]`, `-`, `=`, ↑, ↓ | Change pages |
| Ctrl+Delete | Forget a highlighted learned choice |
| Hold right Alt | Speak, then release to insert the transcript when voice is installed |

If one word is off in a longer sentence, try Page Down before retyping.
With the default five choices per page, up to two more complete readings
can appear on the second or third page. Press Space to accept the highlight.

A capital letter begins a Latin word. Use an apostrophe to separate ambiguous
syllables, as in `xi'an`. A nearby unfamiliar name can be reused temporarily with
its original capitalization if the application provides surrounding text.

Try this [project name check](benchmarks.md#project-names) without changing your word list.

```sh
~/.local/bin/kotovox convert --words /dev/null dakaiaxonping
~/.local/bin/kotovox convert --words /dev/null --context "现在我们使用 AxonPing，" dakaiaxonping
```

### Choosing another reading of a sentence

Try typing `chufanglidelanbeizisuile` in an empty field. In this example,
the first choice has 烂 (rotten) where the writer meant 蓝 (blue).
Leave the Pinyin in place.

![The first page highlights 厨房里的烂杯子碎了](images/typing-first.png)

Press **Page Down**. The second page offers the whole sentence with 蓝.

![The second page highlights 厨房里的蓝杯子碎了](images/typing-next.png)

Press **Space** to insert the highlighted sentence.

![The field now contains 厨房里的蓝杯子碎了](images/typing-done.png)

These screenshots use an isolated GTK 3 field with five choices per page
and no saved choices. Prior text, settings and personal history can change
the order. See the [whole-sentence comparison](benchmarks.md#complete-alternatives-after-a-page-turn).

## Voice, updates and removal

| Command | Effect |
|---|---|
| `./install.sh --voice` | Add offline verbatim dictation with X-ASR and Evil-1. About 273 MiB installed, including 265 MiB of model and dictionary data. `--voice-verbatim` is an alias. |
| `./install.sh` | Upgrade typing and any previously installed voice component. |
| `./install.sh --no-voice` | Update typing only. Leave existing voice files alone. |
| `./install.sh --build-only` | Compile the tools and plugin without installing them or fetching models. |
| `./install.sh --uninstall` | Remove the installed files. Keep settings, vocabulary, learning data and any replay archive. |

Run `~/.local/bin/kotovox status` after an update. The first line
identifies the installed CLI. When installed from a checkout, it
includes the commit and marks tracked local edits with `-modified`.
`archive` identifies the source commit embedded by Git during export.
It cannot detect edits made after extraction. A build with neither
identifier shows only the package version.

Read the plugin and voice lines separately to see whether Fcitx is
using the installed files. An idle voice helper starts on demand.
Run `~/.local/bin/kotovox-voice --version` to check the installed helper's
own revision and selected engine. A typing-only upgrade with `--no-voice`
can leave the helper on an earlier revision. These checks never contact
GitHub or start recording. The engine label does not verify model files.

Run `~/.local/bin/kotovox-voice --status` to see the same version and engine
along with all three opt-ins. It checks only the switches for pronunciation
learning, dictation samples and edit samples. An unreadable or invalid
switch can show `unavailable` and give a nonzero exit code. The settings
apply to eligible fields. They cannot tell you whether a particular
recording was saved or whether the helper currently serving Fcitx is
the same build. Turning all three off still allows local spelling memory.

Before uninstalling, select another input method and remove Kotovox from the group.
The installer stops before changing linked Kotovox library or data directories
that an operation would touch.
An already loaded add-on stays in memory until Fcitx exits. Replacing the library
on disk takes effect at the next start.

### Verbatim dictation

Check the installed mode with `kotovox-voice --engine`, which reports `verbatim`.
X-ASR recognizes Chinese and English, and the same Evil-1 model that ranks typing
candidates helps choose words. Verbatim decoding skips optional deletion of
repetitions and hesitations while keeping punctuation, contextual vocabulary and
explicit personal spellings. The recognizer can still miss words.

Voice upgrades retire the old comparison engines and remove their
unmodified Qwen3-ASR and SentencePiece files. They leave personal data alone.

The voice helper exits after five idle minutes. On Linux with glibc it also
asks the allocator to return unused pages after five quiet seconds. The models
stay loaded until the helper exits. Typing works independently of this process.

## How dictation learns

Hold right Alt. A hollow circle means capture has been requested. The timer starts
at the first sustained signal. A headset waking from sleep can initially send silence.
The indicator never trims the recording. A noise gate can keep the circle hollow
until you speak. Kotovox can still miss a quiet syllable or mishear a name.

The words shown while you speak are a preview. Keep the field focused
until the result appears. Press Esc while holding right Alt to cancel.
Switching to another window before the final result cancels the pending
dictation when the application reports the focus change.

The last eight turns in a field can supply vocabulary for the next recording.
A dictation counts once, as does a line you typed and submitted separately.
Names, uppercase initialisms such as `ML`, two-word English phrases and
less common Chinese dictionary words can get a boost after two separate
mentions. Inside an English sentence a whole acronym or a name with
internal capitals can also count. The boost fades with each turn
and stops after four turns without another mention. A spelling you correct
can help immediately. Field hints expire after ten minutes or a change of
field. Repetition alone never adds a term to your saved vocabulary.

A short correction can also stand on its own. Suppose you dictate just a
two-character Chinese word, change one character and press Enter. If the
two characters sound close and this changes a less common dictionary word
to a frequent one, the next standalone dictation of the old spelling can
use the corrected form. This applies to the final result only. A longer
sentence, a number or a true homophone cannot trigger that rule. Enter
the original word on its own and submit it to cancel the preference.
Only the most recent such pair stays in this field's eight turns. The
preference itself adds nothing to the spelling or pronunciation files.

If the field contains `24bit/96kHz`, saying 九十六千赫兹 can produce `96kHz`.
You can also correct a misheard unit directly in the input field and press
Enter. The decoder checks the value, scale and unit against the available
speech candidates. It leaves other values alone. These measurements stay
in the temporary field context.

The input method sees the context the application supplies, along with recent
input in that field. It cannot read a chat partner's replies. For a short name
like 千问 in 通义千问, it can compare similar spellings after hearing the next
word. 大模型 supports 千问, while 千万不要, 今天问 and 天问一号 have different
boundaries or continuations. Correcting one character in the application can
teach the whole name when the application reports the edit. This is a limited
pronunciation and context check. It can still miss new names or dialects.

It expects the names in the line before the cursor, names you have typed, and the names of
your applications, running programs and Git projects. If the line says `Deploy RiverLeaf`,
hold right Alt and say "打开 RiverLeaf 的日志". A local Git project matching an
installed input method uses the spelling from the Fcitx registration. This reads
no project contents. There is nothing to set up, and seeing a name does not save it.

Once the words are in the application, correct them in place. Press Enter or Ctrl+Enter to
send the line, or start another recording. The Return that commits unfinished typing only
finishes the word. When the application reports its text, you can leave the cursor inside
the edit or use another keyboard layout in the same focused field. If you change
`river leaf` to `RiverLeaf` or 游览器 to 浏览器, Kotovox can favor the corrected spelling in a similar context. A correction that sounds quite different counts after the second
time. Changing what you meant, like 今天 to 明天, teaches nothing. In terminals without surrounding text, this depends on the editing keys the input method can follow.

Some applications still report the old text just after a paste. In a
[GTK 4 Wayland test](benchmarks.md#checking-an-edit-after-dictation), typing
the correction worked. After pasting, moving the cursor one character and
back before pressing Enter also worked. Waiting longer alone did not help.
Kotovox cannot learn a replacement that never reaches it. After an editing
shortcut it could not follow, the unchanged text no longer weakens a
previously learned spelling. Kotovox does not read your clipboard.

If you correct `livemap` to `LiveMap`, accepting `LiveMap` next time
preserves the correction. Repeating the edit reinforces it. Later
switching to `LIVEMAP` teaches the new style. A change in case alone
does not add a pronunciation template. Correcting the case of a single
name leaves its neighbours alone.

A new typed name can have 3–24 letters. If you correct `code box` to `Kotovox`, then
restore `code box` in a different sentence, the default decoder can learn both
uses. The typing model reads the words before the edit. During recognition
it compares the current sentence with both uses while X-ASR is still
considering alternatives. A recent topic can break a close tie. The
speech and typing models stay fixed. Highlight the name while typing and press Ctrl+Delete
to forget it and its correction scores.

This also works when the initial speech hypothesis is the name. For
example, after you have explicitly taught both uses, “spell the two
words” can favor `code box` even when the recognizer proposed
`Kotovox`. This requires a clear preference for one original reading
and a close sound match. [See both directions of the test](benchmarks.md#when-recognition-starts-with-the-name).

When you move to a new subject, a name typed in another field can
still supply capitalization and spacing. Hearing a similar sound alone
is insufficient. A recent mention in this field can bring the name
back into contention. A second confirmed correction of the same
reading can also help a longer name in a new field. If you corrected
two different mishearings once each, the counts stay separate.

For example, correcting `web coding` to `vibe coding` once can teach
the pair. Both words of the correction are in the technical dictionary.
This leaves `web` and `web development` alone. An isolated change from
`web` to `vibe` would need a second confirmation.

If you change `river tail` to `River Trail`, the decoder can use either
pronunciation for the phrase. In an unrelated sentence, a single edit
of an ordinary phrase needs support from the surrounding words.
A similar ending such as `river train` alone cannot trigger that
correction. A new pronunciation may need another correction.

For an automatically learned spelling like `ML` or `API`, Kotovox keeps
the correction but waits for the term to appear among nearby names or
recent topics before giving it the usual extra weight. If you taught
both spellings, hearing the short name in a new field still needs a
matching prefix for your correction to help. The base recognizer can
type the name on its own. See the [context and field tests](benchmarks.md#context-and-field-memory)
and [tests on later recordings](benchmarks.md#corrections-on-earlier-recordings).

### Optional pronunciation learning

Install voice support (for example, `./install.sh --voice`).
Check `kotovox status` to make sure Fcitx has loaded the installed plugin.
If an update is pending, log out and back in before testing. Run
`kotovox-voice --learn on` once. The setting survives restarts for this Linux
user. There is no separate training job, open terminal or network service to keep
running. New installations start with this feature off.

1. Dictate with right Alt. Correct a misheard word in the same input field.
2. Within five minutes, send the line with Enter or start the next dictation. When the application
   exposes the edit, Kotovox can link the corrected spelling to the sound of
   that word. A less certain edit may need a second confirmation.
3. Check `kotovox-voice --learn status` for the number of stored pronunciations
   and observations. These counts do not measure accuracy. Accepting the output
   unchanged never trains a pronunciation.

If you say a word twice in one dictation, you can correct just one occurrence
and press Enter. The field must still contain the entire dictation with
only that replacement. If another dictation or edit makes the position
uncertain, Kotovox skips the sound. The template has no stored word position.

The helper learns a small acoustic template for a confirmed word pair. It
can break a close tie between complete candidates that differ only at that
word. For quick speech it can ignore one 40 ms frame at either edge of the
word. After two consistent examples it can also match a syllable spoken
faster or slower than the rest of the word. This uses the existing template.
Very different examples cannot pull a template off course.
It skips ambiguous matches, identical pronunciations and disputed
corrections. The feature cannot introduce an absent candidate or retrain the
base speech and language models. It is experimental. See the
[evaluation and limitations](benchmarks.md#local-pronunciation-learning).

| Command | Effect |
|---|---|
| `kotovox-voice --learn status` | Show the current setting and aggregate counts |
| `kotovox-voice --learn on` | Learn and use local pronunciation templates on future dictations |
| `kotovox-voice --learn off` | Pause learning and matching, keeping templates |
| `kotovox-voice --learn clear` | Turn off the feature and remove saved templates |

The commands affect pronunciation only. Ordinary spelling memory continues to
work. No recording archive is required. The separate `--samples` switch controls
saving audio and transcripts for replay. Treat the derived pronunciation data as
private and keep it out of version control, synchronization and bug reports.
See [Trust boundaries and local data](security.md) for storage and retention.

## Optional personal words and settings

Put one name or voice correction per line in `~/.config/kotovox/words.txt`.

```text
niri
clock code => Claude Code
```

`kotovox words niri xremap` adds names. To preview suggestions from local project
files, run `kotovox words --scan ~/repos/my-project`. Add `--save` to keep them.
The scan looks for repeated names in documentation and configuration files.
Saved names go into your personal list across projects. Typing currently recognizes
names of 2–24 ASCII letters. Names with digits, hyphens or underscores need separate
input. Scan only directories you are comfortable reading and displaying.

All settings in `~/.config/kotovox/config.toml` are optional.

```toml
page = 5             # 3 to 9 candidates per page
spacing = false      # add a space between Chinese and English
punctuation = true   # use Chinese punctuation in Chinese text
fuzzy = false        # zh/z, ch/c, sh/s, ng/n, n/l and f/h
voice = true         # allow the optional voice component
threads = 4          # 1 to 32 CPU workers
```

## Privacy and local files

Typing and dictation run locally without network requests. The decoder can use
surrounding text supplied by the application. Committed alternative selections,
words assembled from parts, explicitly typed names and corrected words of a
dictation, as they were heard and as they were meant, can be stored in
plaintext in `${XDG_STATE_HOME:-$HOME/.local/state}/kotovox/memory.tsv`.
Dictation pairs can also carry 128 numerical weights, a reversal flag and
two summaries of context with 128 signed bytes and an observation count each.
Kotovox does not save audio, transcripts or surrounding sentences to that file.

With [pronunciation learning](#optional-pronunciation-learning) enabled, the
helper stores up to 64 unencrypted acoustic templates in the state directory's
`pronunciations/` folder. These features may identify the speaker. Removing
a name with Ctrl+Delete does not erase this separate file. Use
`kotovox-voice --learn clear` to erase the templates.

For private replay tests only, run `kotovox-voice --samples on` after loading the updated
plugin. Use `--samples status` to check usage and `--samples off` to stop without deleting.
Committed microphone dictations up to ten minutes are stored locally in plaintext under
`~/.local/state/kotovox/test-samples/` (subject to state path overrides). Each contains
`audio.wav`, `raw.txt` before substitutions, `final.txt` as sent to the app, and `timing.json` with relative durations, signal onset and time from stop to result in the helper.
Clips exceeding the remaining 256 MiB file budget are skipped. Keep this folder out of backups
and bug reports. Disabled by default. See [trust boundaries and local data](security.md).

`kotovox-voice --samples timing` reads timing files only. It reports the median,
P95 and counts within 250 ms by clip duration. With an updated plugin, new
samples also include the interval from key release at Fcitx to the return
of its commit call. This covers helper processing and excludes application
rendering. Each metric uses its own sample count. Older clips with missing
measurements never contribute zeros.

If the start of a sentence is missing, compare the time to the first device
buffer with the position of the first sustained signal in the audio. A device
can start delivering buffers full of silence before speech reaches it. A pause
before speaking can give a similar result.

For captures lasting at least two seconds, the same command compares the
audio duration with the helper's elapsed time from start to stop. A low
minimum is a reason to check capture and resampling. A final device buffer
can push this ratio above 100%. A full duration cannot rule out silence
or a recognition error. No new recording or extra logging is required.

To compare fast and relaxed speech, use [independent transcripts](benchmarks.md#separating-development-from-evaluation).
A corrected span establishes only that span. Keep whole sessions, days and
topics apart. Run `kotovox-voice --bench clips.tsv --check`, then replace
`--check` with `--stock --stream --split dev`. Set aside `test` until the
configuration is fixed. For all-Han references with at least eight characters,
the scorer also groups edits by reference characters per second, including
pauses. A missed word cannot change the group. The simulated final decode
time excludes device waits and application drawing.

At the start of a recording, the helper can refresh application, process and Git project names. It caches these names in memory for reuse and does not save the discovered list to disk.
Canceling discards pending choices. Fields marked as sensitive or password bypass
conversion and voice. Applications must supply those flags. See [Trust boundaries and local data](security.md).

**XIM on X11** can leave sensitive fields unmarked. Use a direct keyboard
layout for passwords. Preedit and candidates can be visible while typing.
Kotovox still composes and dictates over XIM. It uses the bundled vocabulary
and ignores personal choices, `words.txt`, desktop names and pronunciation
templates. It skips cross-commit context, learning, correction feedback and
test capture even if enabled elsewhere. Update both the plugin and the
helper for this behavior.
An ordinary Fcitx client without surrounding text retains its usual behavior.

The installer manages `${XDG_DATA_HOME:-$HOME/.local/share}/kotovox`. Keep custom
models in a separate `KOTOVOX_DATA` directory. The runtime also supports
`KOTOVOX_CONFIG` and `KOTOVOX_STATE`. For offline installation, populate the Cargo
cache, set `CARGO_NET_OFFLINE=true` and point `KOTOVOX_CACHE_DIR` at downloads named
by the SHA-256 values in [install.sh](../install.sh).

### Testing corrections made after dictation

After enabling microphone samples, you can separately opt into saving short replacements
you type in the same field. Both switches must be on when you start speaking.

```sh
kotovox-voice --edits on
kotovox-voice --edits status
kotovox-voice --edits bench
kotovox-voice --edits off
```

Correct a word and press Enter or Ctrl+Enter within five minutes. Starting another
dictation in the same field first can leave a provisional edit. Restoring the original
word before submission retracts it if the input method can still follow the edit.
Some applications hide text, consume Enter or send incomplete cursor updates. Edits
after submission or a focus change cannot be linked reliably and are skipped.

Each eligible clip gets a private plaintext `kotovox-edits.tsv` with up to four short
substitutions. The original files stay intact and share the same 256 MiB limit.
Replay reads submitted cases locally, one complete clip at a time. It prints
totals only. All three modes use the same archive and omit live field context.

| Command | Information used during replay |
|---|---|
| `kotovox-voice --edits bench --stock` | Verbatim, built-in vocabulary, no personal or desktop hints |
| `kotovox-voice --edits bench` | Installed mode, current spelling memory and local name hints |
| `kotovox-voice --edits bench --pronunciation` | Same local setup plus read-only pronunciation matching, which must already be enabled |

The report counts sentence edits and exact word sequences. It also checks
the edited spellings separately. Each spelling must be unique and match
the nearest two letters or digits on each side, where present. Ambiguous
cases and other changes remain unresolved. The tested text never supplies
a hint for that recording.

For pronunciation, **requested** counts edited pairs that the current
vocabulary offered for matching. **Saved** counts pairs with a corresponding
template. **Loaded** counts the intersection for the same key. A loaded
template need not change the transcript.

The **edited** count uses the fragments stored with a clip. For instance,
changing `web coding` to `vibe coding` records just `web` and `vibe`. The
**expanded** count checks the longer pair separately when the public
dictionary and the edit position recover it unambiguously. Only a single
submitted edit with distinct sounds qualifies for that second check.
It uses the current dictionary after decoding, so it cannot establish
what an older version enrolled. Never add the two counts together.

A submitted edit can qualify for replay without
having a confirmed mapping or a usable sound alignment. The current memory
may already include earlier edits from these recordings. Use fresh material
with independent references to evaluate recognition on new speech.
Replay never enrolls a template or updates spelling memory.
`--samples off` also turns off edit capture. After restarting sample collection,
run `--edits on` separately to opt back in. Use `--edits clear` to turn it off and
erase only these annotations, keeping the recordings and pronunciation templates.

## GTK 3 and X11 input

If an X11 field shows literal letters while Kotovox is selected, check whether its
GTK 3 runtime ships an Fcitx input module. For a runtime with only XIM, try
`gtk-im-module=fcitx:xim` under `[Settings]` in `~/.config/gtk-3.0/settings.ini`
and reopen the affected application. The Kotovox installer leaves GTK settings alone.
Test with `ni` and Space.

In a scaled, embedded XIM view, leave the pointer near the field when starting
to type. Kotovox can use that position once to check the reported caret. It
keeps the original coordinates if the evidence is unclear. This optional
[placement check](design.md#xim-candidate-placement) builds when the
Fcitx XCB module headers and `xcb` development files are available.
If you install them later, rerun the installer. A change in optional
package availability triggers a new plugin build, even in the same
target directory. Restart Fcitx when convenient to load the new library.
