# Reproducible checks

[Typing](#run-locally) · [CPU load](#comparing-the-same-work-under-contention) · [Stock speech](#speech) · [Speaking rate](#speech-rate-and-pauses) · [Streaming](#short-clips-and-joined-speech) · [Spelling in context](#context-and-field-memory) · [Pronunciation](#when-one-syllable-changes-pace) · [Application timing](#release-to-application-drawing) · [Edit samples](#post-commit-edit-samples) · [Focus changes](#losing-focus-during-dictation) · [X11](#embedded-xim-candidates)

Typing, context choice and speech are separate measurements. A spelling
decision with a supplied sound sequence does not test the microphone or
acoustic recognition. The historical comparisons below use different
builds, scoring units and local hints. Compare rows within one experiment.

These 40 examples were written for Kotovox as a small regression check. They include
ordinary sentences, technical names, key slips, surrounding text and explicit syllable
boundaries. The choices are intentional and the answers are visible. No population-level
accuracy estimate or comparison with another input method is intended.

## Run locally

Use the default typing install from the [README](../README.md). From the repository root,
run the following commands with the same model and dictionary.

```sh
~/.local/bin/kotovox bench docs/benchmarks.md --words /dev/null
~/.local/bin/kotovox bench docs/benchmarks.md --words /dev/null --keys
```

The benchmark reader selects tab-separated rows with `full` in column two. The
[typing examples](#original-typing-examples) double as the input file. A hit requires the entire first
candidate to match the reference after ignoring whitespace and ASCII letter case.
The separate case-sensitive column preserves capitalization.

The first command converts complete sentences and clears model context between rows.
The second converts after every new key and times that operation, including partial
syllables. Both score the final candidates. Neither measures drawing or application
latency. To inspect misses, add `--output` with a fresh filename outside the checkout.
The resulting file contains text and should be kept private.

Add `--keys --interval-ms 50` for a scheduled arrival every 50 ms. A late
conversion shortens the wait until the next key. The additional response
line includes wake-up and queueing delays from the scheduled arrival to the
end of conversion. It excludes Fcitx and drawing. Without this option keys
arrive back to back. From `89259ca` onward, typing and speech use nearest-rank
percentiles. Earlier typing runs used the zero-based index
`floor((count - 1) × fraction)`.

## Results on one machine

Measured on 28 December 2026 on an AMD Ryzen 9 9955HX with AVX-512 VNNI, CachyOS,
Rust 1.101.0, release LTO, four workers and beam width eight. The installer supplied
the pinned Evil-1 Q8_0 model and a 928,852-entry dictionary. Fuzzy rules were off.
All three per-key runs and the whole-sentence run gave identical final first pages.

| Group | First choice | Cases |
|---|---:|---:|
| Daily | 11 | 12 |
| Mixed | 12 | 12 |
| Slip | 5 | 8 |
| Context | 4 | 4 |
| Boundary | 4 | 4 |
| Total | 36 | 40 |

| Run of 862 keystrokes | Median | P95 | P99 | Maximum |
|---|---:|---:|---:|---:|
| 1 | 1.63 ms | 4.25 ms | 5.91 ms | 11.97 ms |
| 2 | 1.50 ms | 3.84 ms | 5.03 ms | 11.35 ms |
| 3 | 1.51 ms | 4.01 ms | 5.48 ms | 11.20 ms |

A fresh checkout of `d633af0` on 29 December used the same machine, a
disposable home, a fresh dictionary from the pinned inputs and no personal
words. Three more runs matched 36/40 first choices each, including 12/12
mixed examples. P95 was 4.07, 4.05 and 4.04 ms. P99 was 5.41, 5.36 and
5.76 ms. Peak resident memory for the standalone CLI was about 129 MiB.
This is a regression check on known examples.

Summing the installed files in a separate verbatim build at `a133cd4`
gives about 273 MiB, including 265 MiB for the dictionary and models.
Typing alone takes about 101 MiB. These are disk sizes. They exclude
build caches, saved user data and any retained weights from other modes.
An additional 862-key run at that revision after a missing-file recovery
kept 36/40 first choices and measured 5.02 ms at P95.

After the voice changes, a second session alternated the installed baseline
`d7c8392` and `8506821` for three runs each, using the same 862 conversions and
empty personal word list. Baseline P95 was 5.18, 5.13 and 5.30 ms. Updated P95
was 4.64, 5.10 and 5.17 ms. All six runs kept 36/40 first choices and
met the 10 ms P95 target in that session.

One whole-sentence run took 17.70 ms median and 31.49 ms P95. That workload starts
with a full string of keys. Per-key performance benefits from cached prefixes.

The four misses remain in the fixture. The decoder chose 烂杯子 for 蓝杯子, interpreted
a slipped 葡萄 as part of 葡萄酒, and failed to repair the repeated vowels in two
other entries.

### Repeated final vowels

The keys in `ditieezhanchukou` can be read as five syllables plus an
extra `e`. Previously any complete spelling disabled the double-key check.
The revised graph keeps that literal path and may also consider `di tie
zhan chu kou`. After ordinary pruning, charge the alternative the usual
typo cost minus one syllable, plus eight log units. An explicit apostrophe,
an initial instead of a full syllable, a possible longer reading of the
second vowel, or a dictionary word joining the two syllables can block
this alternative. Earlier learned selections for the full keys still win.

Use the [paired example](../crates/kotovox-cli/examples/vowels.rs) with the
installed dictionary and typing weights. It reads the second column of
local tab-separated reference files. The other columns are ignored. It
opens no audio, loads no user vocabulary and prints only counts.

```sh
cargo run --locked --release -p kotovox-cli --example vowels -- \
    read-dev.tsv read-test.tsv asc-dev.tsv asc-test.tsv read-new.tsv
KOTOVOX_DATA="$HOME/.local/share/kotovox" cargo test --release --locked \
    -p kotovox-fcitx --lib tests::installed_model -- --ignored
```

Use [FLEURS Mandarin](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data/cmn_hans_cn)
in original row order, taking the first occurrence of each raw transcript
(column three) in dev, test and train. Put train last as `read-new.tsv`.
For [ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND/tree/737e9800ae31be9932ba8464c80366559bd28424)
use validation then test transcripts in file order. Retain rows containing
letters or numbers. Replace field separators and line breaks inside a
transcript with spaces. Put the file identifier before each transcript.
No external fixtures ship here.

Take at most one six-character span per row. Each character must have one
unambiguous dictionary spelling at least two letters long. Repeat the final
`a`, `e` or `o` of the first eligible interior syllable before a letter other than those three.
Skip an existing double and reject reused key sequences. Score both the
untouched and altered input, with no preceding text. The corpus supplies
the answer, never a model prompt. These are simulated slips. The short
spans lack sentence context and may begin or end mid-word.

| Set | Pairs | Clean first / page | Doubled first / page |
|---|---:|---:|---:|
| FLEURS dev | 94 | 63 / 76 | 40 / 48 |
| FLEURS test, explored during development | 241 | 154 / 186 | 89 / 109 |
| ASCEND, both splits, also used in development | 493 | 340 / 394 | 131 / 165 |
| FLEURS train, held aside for this change | 1,003 | 618 / 734 | 350 / 449 |

With the previous spelling logic no altered row matched on the first page.
On the last set all 1,003 clean first pages were unchanged. In a separate
per-key pass on those pairs, P95 was 4.02 ms before and 4.30 ms after over
37,051 prefixes on four physical cores. The first choices matched the
whole-string pass. This single pair of runs cannot establish a speed change.

In a development sweep, costs of 2, 4 or 6 admitted false changes among
66 hand-built guard cases. Eight kept all literal first choices. Ten
recovered fewer slips on the 94 development pairs. A further probe placed each of 22 dictionary
readings ending in a separate, repeated vowel in three carrier phrases.
One first choice regressed. Protecting these two-syllable words restored
all 66 original pages, at the cost of fewer automatic recoveries. The
[original typing examples](#original-typing-examples) now score 38/40
first choices and 7/8 slips. The color and grape ambiguities remain.
The ignored Fcitx tests above exercise both kinds of vowel input through
backspace, retyping and Space in a transient field, without a live desktop.

#### Complete alternatives after a page turn

Using the same pairs and five choices per page, compare the first ten
choices before and after keeping more of the final search results. A full
match needs the whole text and must consume every key. The weaker start
check counts any nonempty candidate that starts the reference, including
a full match. It says nothing about how hard it is to finish typing.
The `vowels` example prints both counts. To reproduce the earlier limit
in the same example set `more` to zero in `Converter::convert`.

| Set | Pairs | Full clean | Full doubled | Any start clean | Any start doubled |
|---|---:|---:|---:|---:|---:|
| FLEURS dev | 94 | 76 → 81 | 48 → 50 | 93 → 93 | 93 → 93 |
| ASCEND dev | 251 | 201 → 211 | 91 → 95 | 246 → 246 | 245 → 245 |
| FLEURS test | 241 | 186 → 194 | 109 → 114 | 231 → 232 | 231 → 231 |
| ASCEND test | 242 | 193 → 204 | 74 → 83 | 239 → 239 | 238 → 238 |
| FLEURS train | 1,003 | 734 → 780 | 449 → 484 | 954 → 954 | 951 → 951 |

Simply inserting two extra sentences on the second page raised full matches
on the two development sets from 416 to 449 across 690 inputs. It also
reduced matching starts from 677 to 665. Keeping unique starts and applying
the score cutoff recovered all 677 starts with 437 full matches. The last
three sets were kept out of that decision. They have been used in other
typing experiments.

An instrumented CLI at `c9763bd` compared the first five texts in order
after each key, with and without the extra readings. All 37,051 prefixes
of the FLEURS train pairs and all 862 prefixes in the original examples
matched. With the pinned model, type `chufanglidelanbeizisuile` in an
empty field with no personal words. The first choice still uses 烂杯子.
Page Down followed by Space committed 厨房里的蓝杯子碎了 through both
the Fcitx interface test and an isolated GTK entry.

We also tried a different pruning rule before the last search step.
Permit a gap of six log units when the last character and its starting
position match the best path. For the other paths allow the usual five
for the first two survivors, then 4.5. Check the same vowel pairs and a
second set swapping the final two letters of the first interior syllable
with at least three letters and two different final letters. For swaps
skip the double-vowel filter. Count clean and altered inputs separately.
The two sets can overlap.

The two development splits gained two first-page hits in 690 vowel inputs
and one in 816 swap inputs. The other three splits lost two hits in 2,972
vowel inputs and two in 3,562 swap inputs. All first-choice hit indicators
stayed the same. Despite evaluating about 1% fewer new model states and
recovering the grape example on the first page, we kept the fixed margin.

### Under CPU load

On 29 December the same machine was also running unrelated work. We ran
the release CLI built from the `3fbe827` source archive with the same pinned
inputs, an empty personal word list and the default four workers.

```sh
kotovox bench docs/benchmarks.md --keys --words /dev/null --threads 4
```

| Run in time order | CPU busy | Median | P95 | P99 |
|---|---:|---:|---:|---:|
| 1 | 99.2% | 7.50 ms | 23.99 ms | 37.95 ms |
| 2 | 99.4% | 7.99 ms | 24.65 ms | 38.18 ms |
| 3 | 99.9% | 26.65 ms | 71.92 ms | 99.82 ms |
| 4 | 99.8% | 30.10 ms | 75.26 ms | 120.40 ms |
| 5 | 20.3% | 1.84 ms | 4.91 ms | 7.58 ms |
| 6 | 22.3% | 1.83 ms | 4.86 ms | 7.23 ms |
| 7 | 21.1% | 1.89 ms | 5.19 ms | 7.59 ms |

Each run converted 862 prefixes and matched 36/40 final first choices.
CPU busy is the share of aggregate time across 32 logical CPUs spent
outside idle and I/O wait, from two reads of `/proc/stat` around each run.
It includes the benchmark itself. The four busiest runs missed the 10 ms
target. One and two workers also missed it under contention. Background
work varied, so these runs cannot rank thread counts or predict latency
from utilization alone. Measure both quiet and busy periods on the same
build before changing the default. Rendering is excluded.

### Comparing the same work under contention

The [contention example](../crates/kotovox-cli/examples/contention.rs)
runs two release builds in A, B, B, A order. Run from the checkout. Point
`KOTOVOX_DATA` at the same dictionary and model for both binaries. Use
`lscpu -e=CPU,CORE,CACHE` to select four physical cores available to your
process. Set `CPUS` to that comma-separated list, and set `OLD` and `NEW`
to the paths of the two CLIs.

```sh
cargo build --locked --release -p kotovox-cli --example contention
for busy in 0 2 4; do
    taskset -c "$CPUS" target/release/examples/contention "$OLD" "$NEW" "$busy"
done
```

The last argument sets the number of competing integer loops. Both the
CLI and those loops inherit the same CPU set. The example checks the
complete final first page of each fixture, including order and spelling,
and removes each temporary result. It never starts Fcitx.

If a change intentionally affects ranking, append `--compare-pages`
after the thread count or the optional interval. Keep both CLI builds
and the fixture file fixed during a run.

```sh
taskset -c "$CPUS" target/release/examples/contention "$OLD" "$NEW" 0 --compare-pages
```

Each build must reproduce its entire output table on its second run.
Check that the category, keys and accepted answers agree row by row.
Count changes to the whole page and to its first choice, including
case and spacing. Gains and losses use the CLI's more permissive
first-choice score. Reversing the arguments exchanges gains and losses.
Without the flag, a difference between builds still fails the check.

The first comparison used two cores from each of the two L3 caches of
the machine above. Speech tests ran on other physical cores. Each entry
shows P95 conversion time in milliseconds for both runs of 862 prefixes.
The baseline was `269f4c6`. The second build lets running threads take the
unclaimed ranges of delayed workers. Both used the original kernels,
four model threads and the same beam.

| Competing threads | Before | With sharing |
|---:|---:|---:|
| 0 | 28.08, 50.42 | 14.87, 9.74 |
| 2 | 83.51, 53.94 | 12.89, 12.58 |
| 4 | 149.02, 120.53 | 23.68, 24.68 |

All 12 runs agreed on every final first page. First choice and first
page both scored 36/40. Even zero competing loops on that CPU set did
not guarantee 10 ms at P95. Scheduling, shared resources and the choice
of cores matter. An experiment batching four adjacent weight rows sped
up a small matrix loop but increased end-to-end conversion time on the
same input, so the existing row layout remains in use.

The second comparison used four cores sharing one L3 cache, with the
other benchmark jobs stopped. Both builds used `f86945d`, including the
repeated-vowel check. Build A used `crates/kotovox-lm/src/pool.rs` from
the parent of `bb64957`. Build B kept the shared work queue. All 12 runs
returned identical final first pages and 38/40 correct first choices.

| Competing threads | A, P95 ms | B, P95 ms |
|---:|---:|---:|
| 0 | 4.13, 4.09 | 4.09, 4.09 |
| 2 | 47.94, 47.97 | 10.58, 10.60 |
| 4 | 69.75, 73.24 | 13.45, 13.28 |

The 10 ms P95 goal is still open under pressure. Repeating B with one to
four inference threads on the same CPU set gave 12.80–15.91 ms at four
busy loops. Two inference threads were best with two competing loops
(5.68 and 6.05 ms), but slower with no competition (5.97 and 6.01 ms vs
4.12 and 4.13 ms with four inference threads). We kept the default of
four and the existing thread setting.

#### Even widths in the AVX-512 kernel

On 29 December, repeat the closed-loop comparison above with a native
release build of `869bab2` and the same sources exposing the even block
count in the VNNI loop. This lets the compiler separate the odd tail of
a row from the common path for Evil-1's 20 and 56 blocks. Keep odd rows
valid for other models. Use four physical cores sharing one L3 cache.
Speech experiments ran on the other cache. Each load had two invocations
of `contention` in the original order and four with the binary arguments
reversed. Each invocation runs both programs twice.

| Competing threads | Prior P95 ms | Revised P95 ms | Prior P99 ms | Revised P99 ms | Pairs with lower P95 |
|---:|---:|---:|---:|---:|---:|
| 0 | 5.06 | 4.985 | 6.90 | 6.405 | 11/12 |
| 4 | 16.72 | 14.385 | 27.50 | 21.945 | 12/12 |

Each cell is the median of 12 per-run percentiles rounded by the CLI to
0.01 ms. Pair consecutive runs of different builds within each invocation.
The maximum delay did not consistently improve. All runs scored 38/40
and agreed on the final first pages. Compare within each row. Other
load and clock speeds differed from the earlier pool measurements.

In a separate correctness check, an instrumented CLI compared the full
first page after each key with two inference threads. Every ordered
list of candidate texts matched on all 862 prefixes of the original
examples and 37,051 prefixes of the [FLEURS clean and doubled
examples](#repeated-final-vowels). Input reporting was confined to these
public fixtures in a temporary build.

We also tried sharing a negated VNNI offset as the initial integer
accumulator. The native build won 11/12 paired P95 comparisons under
four busy loops (medians 16.10 → 15.20 ms). A second comparison of
portable release builds won only 7/12, with medians 14.38 → 15.07 ms.
The comparisons used different core sets. Three variations also
moved the grouping of inputs outside the row loop to reuse validation.
Each lost all four paired P95 comparisons with no competing loops.
We kept the existing matrix loop.

#### Reusing a weight block with AVX2

For each batch of up to four inputs, read the 32 weights and their
scale once and keep a separate accumulator per input. The arithmetic
order inside each dot product stays the same. Compare to `2c92eb8`
with the same four-core contention example. Use two pairs of builds with
`Level::detect` pinned to AVX2 after checking that it is available.
One pair uses portable compiler settings, another
`-C target-cpu=x86-64-v3`. This exercises AVX2 on a processor that
also has AVX-512. A separate pair based on `1b875ee` uses native
dispatch and selects the unchanged VNNI path on this processor.

| Build | Competing threads | Prior P95 ms | Revised P95 ms | Prior P99 ms | Revised P99 ms | Lower P95 |
|---|---:|---:|---:|---:|---:|---:|
| Portable, first | 0 | 15.375 | 12.45 | 24.31 | 18.275 | 4/4 |
| Portable, first | 4 | 37.265 | 34.145 | 56.7 | 53.06 | 3/4 |
| Portable, repeat | 0 | 13.11 | 11.745 | 21.28 | 17.355 | 4/4 |
| Portable, repeat | 4 | 40.875 | 30.13 | 64.975 | 48.275 | 4/4 |
| x86-64-v3, first | 0 | 10.845 | 10.925 | 17.19 | 16.625 | 2/4 |
| x86-64-v3, first | 4 | 35.82 | 34.76 | 55.49 | 54.675 | 3/4 |
| x86-64-v3, repeat | 0 | 13.92 | 13.06 | 22.31 | 19.505 | 4/4 |
| x86-64-v3, repeat | 4 | 54.63 | 47.955 | 83.4 | 70.09 | 4/4 |
| Native, VNNI | 0 | 10.515 | 11 | 14.705 | 15.31 | 1/4 |
| Native, VNNI | 4 | 31.32 | 30.9 | 44.255 | 47.115 | 2/4 |

Within each row use the median of four percentiles from each build.
Run A, B, B, A and then reverse the arguments. Both builds agreed
on the final pages and scored 38/40 on each run. Other work varied,
including during the repeats. Only compare pairs within the same row.
The variation on the unchanged path illustrates timing noise. The
portable build had a lower median P95 in all four rows. The gains at x86-64-v3 were less consistent. This does not
establish a general speedup across processors.

The unit test compares batches to single-input calls bit for bit with
one, three, 20 and 56 blocks. An instrumented AVX2 comparison also
matched all 37,913 first pages in the prefix check described above.

#### Fixed keystroke intervals

A closed loop waits for each answer before adding the next key. To measure
queueing, use a fixed 50 ms interval with the same A/B pool substitution
on `89259ca`. Run `contention` with a fourth argument of `50`. Use four
inference threads on the same four cores. Alternate A, B, B, A. Each run
made 862 conversions, including their prefixes. All final pages matched.

| Competing threads | A, response P95 ms | B, response P95 ms | B, response P99 ms |
|---|---:|---:|---:|
| 0 | 6.51, 7.45 | 7.09, 7.08 | 9.65, 10.30 |
| 4 | 234.74, 182.85 | 23.31, 22.22 | 36.73, 37.33 |

Other speech benchmarks ran on a different L3 cache. In an earlier run
with speech on separate cores sharing the same L3, B reached 23.92 and
23.51 ms under the same four busy loops. CPU scheduling, clock speeds
and wake-up delays are uncontrolled. In a further run with four busy loops
and one through four inference threads in forward then reverse order,
two threads had the lowest P95 at 18.02 and 18.58 ms. None met the 10 ms
goal under this load. There is no priority override.

With the host scheduler free to use all 32 logical CPUs, other work
including speech evaluations in progress and no artificial busy loops,
the same 50 ms exercise measured P95 of 9.91 and 8.35 ms for A, 9.42
and 8.40 ms for B. The load varied during this run. All four runs had
the same final candidate pages.

## Long compositions

This Bash command measures six separate compositions of 96 identical letters each.
The answer column contains a placeholder (`-`), so ignore the hit rates.

```bash
printf -v padding '%96s' ''
for key in z x a b n k; do
  printf '%s\tfull\t-\t\t%s\t-\n' "$key" "${padding// /$key}"
done | ~/.local/bin/kotovox bench /dev/stdin --words /dev/null --keys
```

| Decoder run, 576 keys | Median | P95 | P99 | Maximum |
|---|---:|---:|---:|---:|
| Previous decoder (`19e22ab`) | 7.82 ms | 35.89 ms | 171.10 ms | 203.62 ms |
| 1 | 4.72 ms | 8.68 ms | 13.78 ms | 22.13 ms |
| 2 | 4.50 ms | 8.62 ms | 12.80 ms | 21.76 ms |
| 3 | 4.64 ms | 8.62 ms | 13.08 ms | 21.58 ms |
| 4 | 4.96 ms | 9.77 ms | 14.48 ms | 25.98 ms |

Run 4 immediately followed the previous decoder using the same dictionary and model.

In a separate integration check, a local D-Bus client sent the same keys to the
release add-on in an isolated Fcitx session using `ProcessKeyEventBatch`. The three
round-trip P95 values were 9.69, 9.51 and 9.80 ms, excluding rendering. The combined
result hides slower patterns. For repeated `z` alone, P95 was 14.02–16.32 ms.
The 10 ms P95 target is a development goal and individual keys can take longer.

## Project names

In a separate check, we typed `dakai` followed by each of 12 unlisted names in
lowercase. The expected first choice was 打开 followed by the original spelling.
Each name appeared three times in a disposable project's README. We previewed
the names with `kotovox words --scan` and saved them to a temporary personal
list for the last condition. No other words were in that list.

| Condition | Ignoring case | Exact case |
|---|---:|---:|
| Empty context and list | 5/12 | 0/12 |
| Preceding text `现在我们使用 NAME，` and empty list | 12/12 | 12/12 |
| Context removed, list still empty | 5/12 | 0/12 |
| Empty context after saving the names | 12/12 | 12/12 |

The names were QuenVox, VinterKite, HexaDrop, LumaForge, Zorvix, Rivermill,
Velquar, JunoDesk, AxonPing, NorviPack, Brissom and PatchCove. This checks how
spelling hints affect a single phrase. All names use letters only, and the
capitalization of a new name is ambiguous without a hint. These results are
separate from the 40 examples above.

## Speech

With the optional voice installation, create a local TSV with a WAV path and a
reference transcript on every row. The path may be relative to the TSV. An
optional third column names one target of 2–24 ASCII letters in the transcript.
The scorer checks it as a whole token with exact capitalization and no inserted
spaces. Only the scorer sees this column. For example, with literal tabs,

```tsv
sample.wav	请打开RiverLeaf的日志	RiverLeaf
control.wav	Please open the code box.
```

For a baseline, add `--stock` after the manifest path. It requires the installed
dictionary, typing model and speech model. It uses four workers and verbatim
recognition even in a Repair build. It keeps technical terms from the installed
dictionary, ignores local settings and learned spellings and never looks up
programs or project names. Report the revision and the model sources. This
option does not verify custom file contents or pin the CPU.

```sh
~/.local/bin/kotovox-voice --bench /path/to/speech.tsv --stock
```

Omit `--stock` to include local vocabulary, system names and the installed voice
mode. Neither run receives a live field, its topic or speaker templates.
Regular runs with empty settings and state directories can still use desktop
names. Both modes clear the model's text cache between files. Recognition time
includes hint preparation and cache clearing. Add `--stream` for deterministic
one-second previews followed by the last nonempty chunk. The reported tail
is only the last decode and optional repair. No real-time waits, device tail,
interrupted preview or rendering are simulated. For live samples see
[`--samples timing`](guide.md#privacy-and-local-files).

The scorer reports insertions, substitutions and deletions on a shortest
character edit path. A tie favors a match or substitution, then a deletion,
then an insertion. A missed clip has speech in the reference and zero
alphanumeric characters in the result. The initial case-sensitive name
check runs before normalization. The scorer never supplies the answers to
the recognizer.

To count unwanted output on noise, append a row with the WAV path and a
**literal trailing tab**. The empty second column marks a no-speech control.
Missing columns, space-only references and empty WAVs are errors. Each control
with any output, even punctuation, counts once. Controls do not enter the
speech character error rate. The duration and recognition time cover both.

```sh
printf '%s\t\n' /path/to/fan.wav >> /path/to/speech.tsv
```

The command lowercases text and retains letters and digits for character edit
distance. Unexpected Latin letters still count in the Han-reference subset.
Use recordings you are authorized to process. No audio is included. Timing
excludes model loading, per-file setup, WAV reading and application rendering.
It cannot measure release-to-insertion latency.

### Isolation check

On a system with the ALSA speaker-test WAVs, use fresh configuration and state
directories outside the checkout. Compare the first and last reports below,
ignoring timing. The middle report should respond to the deliberate substitution.
The noise row tests reporting separately from word accuracy.

```sh
(
  set -eu
  work=$(mktemp -d)
  export KOTOVOX_CONFIG="$work" KOTOVOX_STATE="$work"
  sounds=/usr/share/sounds/alsa
  printf '%s\tFront Center\tFront\n%s\tFront Right\n%s\t\n' \
    "$sounds/Front_Center.wav" "$sounds/Front_Right.wav" "$sounds/Noise.wav" > "$work/check.tsv"
  ~/.local/bin/kotovox-voice --bench "$work/check.tsv" --stock
  printf 'Front => JuniperSky\n' > "$work/words.txt"
  ~/.local/bin/kotovox-voice --bench "$work/check.tsv"
  ~/.local/bin/kotovox-voice --bench "$work/check.tsv" --stock
  unlink "$work/words.txt"
  unlink "$work/check.tsv"
  rmdir "$work"
)
```

In a local check both stock runs yielded 0/21 character edits, 1/1 exact
names and 0/1 outputs on noise. The ordinary run with the deliberately
incorrect rule had 18/21 edits and 0/1 exact names. This verifies isolation
on a small fixture. It gives no estimate of conversational accuracy.

### Separating development from evaluation

For a new evaluation, record human speech with permission. Have a listener
transcribe what was said, including restarts, before inspecting model output.
Do not use raw recognition, submitted text, an automatic teacher or an
isolated correction as a complete reference. Use opaque tags in a private
TSV outside the checkout. Each line below contains eight tab-separated fields
in the order WAV, verified transcript, expected spelling, unwanted spelling,
split, speaker, recording day and topic. Either spelling field may be empty.
Use three empty text fields on noise. Never add a header other than a comment
starting with `#`.

```tsv
first.wav	请打开RiverDock的日志	RiverDock	river dock	dev	self	d1	project
later.wav	这两个词是river dock	river dock	RiverDock	test	self	d2	spelling
noise.wav				test	self	d2	room
```

```sh
kotovox-voice --bench /private/reviewed.tsv --check
kotovox-voice --bench /private/reviewed.tsv --stock --stream --split dev
# Fix the configuration before scoring the held-out rows.
kotovox-voice --bench /private/reviewed.tsv --stock --stream --split test
```

Use `self` for every row when testing one person's future recordings. For
generalization to other speakers, give each speaker a separate tag. The
loader rejects mixed protocols and overlapping speakers, days or topics,
ignoring ASCII case. Keep the same label for the same entity. Tags allow
ASCII letters, digits, hyphens and underscores. The split check also rejects
duplicate audio after 16 kHz mono PCM16 conversion, and normalized prompts
of six or more characters shared between splits. It cannot detect relabeled
groups, excerpts, re-recordings or other near duplicates. Inspect these
manually. Both splits need speech. Validation opens all WAVs without running
the model, and keeps no fingerprints on disk.

The expected spelling must appear in the reference exactly, with ASCII
word boundaries. The unwanted spelling must be absent ignoring ASCII case.
Include both directions of ambiguous pairs, and natural pauses, fast speech,
interruptions and unfamiliar names. Report each denominator, including
non-speech controls. `--stock` isolates a fresh installation. A regular run can
use local names and memory. Keep evaluation references out of that memory.
File benchmarks do not simulate field-local corrections or enroll a speaker.

### Replaying topic memory

Run the same partition twice. For the second pass add `--topics` to
`--stock --stream --split test`. Put recordings in conversation order.
Consecutive rows with the same speaker, day and topic represent one field.
An intervening change, including a skipped row from the other split, clears
its vocabulary. The loader reduces these tags to a sequence number before
recognition. A tag never becomes a hint.

Only earlier nonempty decoded results can contribute votes. Each group starts
empty and uses the [same eight-turn rules](design.md#hints) as an input field.
This test simulates uninterrupted use, so votes age by turns without a wall
clock timeout. It adds no reference text, corrections, saved vocabulary or
desktop names. The extra count reports clips that received a topic hint.
A hint may leave the result unchanged. Compare both expected and unwanted
spellings before interpreting any change in character error rate.

#### Mixed-language conversations

From the [ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND/tree/737e9800ae31be9932ba8464c80366559bd28424)
validation and test partitions, in file order, keep waveforms at least one
second long with at least six alphanumeric characters and no `[UNK]`.
Keep the first occurrence of each lowercased alphanumeric transcript across
both partitions. Exclude validation speakers from test. Then take the
validation conversations tagged `persona` and the test conversations tagged
`technology`. The day column uses session IDs. Recording dates are unavailable,
so this checks separate sessions without establishing calendar-day isolation.
Speakers, sessions, topics, prompts and waveforms pass `--check` for this pair.
Some clips also appear in other diagnostics on this page.

The target is the longest 2–24 character ASCII identifier containing a
capital letter, taking the last on a tie. This probes spelling and includes
ordinary words. On rows without a standalone `AI` in any case, check for
an unwanted `AI`. Test has nine targets spelled `AI`, two `Mac` and one
each of `Windows`, `Alipay` and `OFO`. These labels are used only for scoring.

With `--stock --stream`, the only option varied within each pair was
`--topics`. Replaying on `d62c895` after the noise check gave the same
counts.
Hinted counts clips with at least one term available.

| Partition | Speakers | Clips | Hinted | Character edits | Exact targets | Unwanted AI |
|---|---:|---:|---:|---:|---:|---:|
| Dev, isolated | 3 | 228 | 0 | 580/5,507 | 12/19 | 0/228 |
| Dev, topics | 3 | 228 | 106 | 580/5,507 | 12/19 | 0/228 |
| Test, isolated | 2 | 222 | 0 | 353/4,843 | 9/14 | 0/208 |
| Test, topics | 2 | 222 | 143 | 347/4,843 | 11/14 | 0/208 |

On test the change was from 165 substitutions and 87 deletions to 163
and 83 respectively, with 101 insertions in both. No clip was missed.
In an intermediate run that required initials to be isolated from English
sentences, 137 test clips received hints and nine targets matched.
Keeping whole acronyms and words with internal capitals even in longer
English phrases raised the spelling count without changing normalized edits.
This is an exploratory comparison on very few targets, with one negative
term. It does not establish that other names or speakers will improve.

#### Submitting the previous line

The following local tests take the same eight-column manifest as
[`--topics`](#replaying-topic-memory). They require the installed public
dictionary, both models, speaker and session tags, and **no user profile**.
Use a fresh release process for each partition.

```sh
export KOTOVOX_DATA="$HOME/.local/share/kotovox"
export KOTOVOX_CONVERSATION_TSV=/path/to/conversations.tsv
for part in development evaluation; do
    cargo test --locked --release -p kotovox-voice --no-default-features \
        --bin kotovox-voice "bench::conversation::$part" -- --exact --ignored --nocapture
done
```

Start three temporary sessions with empty memory whenever the field
changes. The first two observe the **same earlier stock transcripts**,
so a change in one replay cannot feed back into the next. Simulate Enter in the first
session without changing the text. In the second, submit the complete
reference in its place. Age the two previous lines and eight turns of
vocabulary through the ordinary session code. Ignore lines with an empty
reference or no stock output. Check each input waveform again after
manifest validation. Decode all conditions at one-second intervals and
score the results before any session receives this row.

- **Stock** starts every row empty.
- **Unchanged** receives the first session's hints, including prior lines.
- **Fresh** receives only the second session's saved spelling memory.
- **Corrected** also gets that session's recent lines and topics.
- **Running** submits its own nonempty results in the third session.
  A previous recognition error can now influence later words. The
  reference and the other sessions' answers never enter this history.

Fresh and Corrected assume a user edits every line that differs,
including punctuation and transcription conventions. Earlier reference
lines can also improve the continuation independently of any learned
preference. This check measures the combined effect. It uses neither
pronunciation templates nor live microphone timing.

The original check used the [same conversations](#mixed-language-conversations)
and the first four conditions. In development the stock string differed from the
unmodified reference on 222 of 228 submissions. The simulated edits
yielded 44 feedback messages for pronunciation learning. For the other
two speakers the counts were 195 of 222 and 28. The helper does not
train on those messages in this experiment.

| Partition | Hints | Edits / characters | Exact targets | Changed / better / worse clips |
|---|---|---:|---:|---:|
| Development | Stock | 580 / 5,507 | 12 / 19 | — |
| Development | Unchanged | 577 / 5,507 | 11 / 19 | 75 / 15 / 8 |
| Development | Fresh | 589 / 5,507 | 11 / 19 | 11 / 1 / 4 |
| Development | Corrected | 575 / 5,507 | 11 / 19 | 55 / 17 / 8 |
| Test | Stock | 353 / 4,843 | 9 / 14 | — |
| Test | Unchanged | 331 / 4,843 | 9 / 14 | 58 / 15 / 4 |
| Test | Fresh | 351 / 4,843 | 9 / 14 | 11 / 1 / 3 |
| Test | Corrected | 334 / 4,843 | 8 / 14 | 63 / 14 / 10 |

Compare each row to stock for the same clip. A changed transcript can
have the same normalized edit distance. No condition added the excluded
term on the 228 development or 208 test controls. Submitting unchanged
text gave the fewest character errors on test, yet did not improve
target spellings. The earlier topics-only comparison scored 11 / 14
with 347 errors. The two measures can move in opposite directions.
Two conversations are insufficient to rank these choices for a new user.

#### Carrying mistakes into the next turn

Repeat the first four conditions on `398db8a` and add a fifth.
The Running session supplies
its own earlier text as well as any temporary topics it produced.
First use the 450 rows above. Then form longer series from the
[additional 18 speakers](#when-one-syllable-changes-pace). Both checks
reuse recordings from earlier experiments. Choose these groups before
evaluating the frozen decoder. The order is the dataset's file order
within a field. These are separate utterances by one speaker, without
the other participants' replies. The recording dates and actual pauses
between turns are unknown.

1. From the 8,355 additional clips in training shard order, remove
   transcripts containing `[UNK]` or fewer than six alphanumeric
   characters. Keep the first occurrence of each lowercased sequence
   of alphanumeric characters across the three shards. This leaves 7,272.
2. Group by topic (lowercase ASCII letters and digits), session ID and
   speaker. Of speakers 0001, 0002, 0004, 0005, 0006 and 0008, take
   `persona` in session 1 and `education` in session 2 for development.
   Five speakers contribute 1,123 clips in nine fields. For the other
   12 speakers take `technology`, `sports` and `philosophy` in sessions
   3 and 4. This gives 2,471 clips in 23 fields. A change of field
   clears all three temporary sessions, including their spelling memory.
3. For the two annotations, take ASCII runs of letters, digits or
   underscores, 2–24 characters with at least one capital letter.
   Inspect the previous eight references in that field, newest first
   and left to right within a reference. For the target, take the first
   identifier also present as a complete identifier with the same case in
   the current reference. For the control, take the first that is absent
   even as a case-insensitive substring. A clip can have both labels.
   These labels never enter the decoder.
4. Check the whole manifest with `--check` before running each split.
   Independent processes may handle separate fields. We used batches of
   whole fields with a target size of 135 rows. Include one opposite-split
   row for validation and score only the requested split. Add counts,
   including every character error, before computing rates.

Total character edits. Each column uses the same recordings and references
in a different condition.

| Set | Clips / characters | Stock | Unchanged | Fresh | Corrected | Running |
|---|---:|---:|---:|---:|---:|---:|
| Original development | 228 / 5,507 | 580 | 577 | 580 | 563 | 574 |
| Original test | 222 / 4,843 | 353 | 331 | 349 | 333 | 337 |
| Longer series, development | 1,123 / 28,315 | 2,313 | 2,304 | 2,319 | 2,247 | 2,291 |
| Longer series, test | 2,471 / 66,989 | 5,616 | 5,551 | 5,608 | 5,512 | 5,541 |

Clips with an exact target / clips with an unwanted term. A larger
first count and a smaller second count are preferable. The original
set uses the [earlier annotations](#mixed-language-conversations).
In the longer series the targets are specifically repeated identifiers.

| Set | Targets / controls | Stock | Unchanged | Fresh | Corrected | Running |
|---|---:|---:|---:|---:|---:|---:|
| Original development | 19 / 228 | 12 / 0 | 11 / 0 | 11 / 0 | 11 / 0 | 11 / 0 |
| Original test | 14 / 208 | 9 / 0 | 9 / 0 | 9 / 0 | 8 / 0 | 6 / 0 |
| Longer series, development | 6 / 273 | 3 / 1 | 3 / 1 | 3 / 1 | 4 / 1 | 3 / 1 |
| Longer series, test | 23 / 504 | 7 / 0 | 8 / 0 | 10 / 0 | 12 / 2 | 9 / 0 |

Changed / better / worse clips relative to each row's stock result.
A change in punctuation alone can count as a change with no difference
in normalized edit distance.

| Set | Unchanged | Fresh | Corrected | Running |
|---|---:|---:|---:|---:|
| Original development | 75 / 15 / 8 | 6 / 0 / 0 | 54 / 18 / 5 | 76 / 16 / 7 |
| Original test | 58 / 15 / 4 | 9 / 1 / 1 | 62 / 14 / 9 | 59 / 14 / 5 |
| Longer series, development | 396 / 51 / 46 | 51 / 13 / 9 | 250 / 68 / 39 | 400 / 54 / 48 |
| Longer series, test | 794 / 124 / 114 | 73 / 10 / 11 | 681 / 158 / 112 | 805 / 125 / 107 |

In the longer test series, Running scored 8.27% character
error against 8.38% for Stock. Nine speakers had fewer errors, two had more and one tied.
Pool character counts after omitting each speaker in turn.
The difference between Running and Stock ranges from −0.138 to −0.091
percentage points. Only 23 test clips from eight speakers had a target
in the previous eight turns. There were 12 distinct targets in all.

The original test shows why lower overall error does not guarantee
better names. Running reduced character edits from 353 to 337 but
matched six of 14 targets, down from nine. In the longer test it
matched nine of 23 instead of seven. The results for one speaker are
correlated. Check new conversations before drawing conclusions about
a particular voice.

Repeating the 450-clip original development and test conversations on
`bb6a3c4` kept the Stock, Unchanged and Running counts identical on both
splits and kept unwanted terms at `0`. On development (`228` clips,
`5,507` characters), Fresh scored `580` edits (`4 / 0 / 0` changed /
better / worse vs stock) and Corrected scored `563` (`52 / 18 / 5`),
both matching `11 / 19` targets. On test (`222` clips, `4,843`
characters), Fresh fell from `349` to `344` edits (`10 / 2 / 0`,
`9 / 14` targets) and Corrected fell from `333` to `328` (`62 / 15 / 8`,
`7 / 14` targets). The longer-series rows above remain `398db8a`
results and were not re-run on `bb6a3c4`.

### Sustained noises

Use all five folds of [Karol J. Piczak's ESC-10](https://github.com/karolpiczak/ESC-50/tree/33c8ce9eb2cf0b1c2f8bcf322eb349b6be34dbb6).
Select `esc10=True` from `meta/esc50.csv`. Use the original WAVs with
empty references and `--stock --stream`. Each file lasts five seconds.
Labels describe environmental sounds including sneezes, dogs and crying.
We used the dataset labels without individually certifying that each clip
contains no human speech. Any output on a clip counts once.

On fold 1 some sustained sounds produced long runs of a single character.
Suppress only a window consisting entirely of six or more identical alphabetic
characters, one per piece, with more than twice the acoustic-only piece count
and peak accumulated acoustic evidence below 2.5 natural log units. A strong
emission, a digit or any other character keeps the complete output. This
cannot tell every sustained noise from a softly repeated syllable.

| Clips with output | Before | With the check |
|---|---:|---:|
| Development, fold 1 | 10/80 | 5/80 |
| First check, fold 5 | 11/80 | 9/80 |
| Additional checks, folds 2–4 | 28/240 | 22/240 |

The counts were reproduced on `d62c895`. For a separate
false-rejection check, none of 1,788 nonempty decoder windows in the
69 joined development recordings or 166 in local replay crossed even
the piece-count and evidence thresholds together. Windows include
overlapping previews. This does not measure the probability of losing
a real utterance. The decoder tests include deliberately repeated words,
mixed phrases, short speech and weak acoustic evidence.

### Short clips and joined speech

This check exercises one-second previews, silence at joins and cutting long
utterances. It uses real recordings from [Google FLEURS in Mandarin](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data/cmn_hans_cn)
and [CAiRE ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND/tree/737e9800ae31be9932ba8464c80366559bd28424).
Use dev and validation together, then the two test partitions separately
from development. Some clips occur in other experiments. These sets do
not isolate speakers or dates.

1. Within each partition pair take ASCEND first, then FLEURS in file order.
   Require at least one alphanumeric character and keep the first exact
   transcript. For ASCEND replace tabs and line breaks with spaces and drop
   clips shorter than one second after deduplication.
2. Within each corpus take the first 64 for short clips. For the next rows,
   concatenate consecutive 16 kHz waveforms without changing speed. Cycle
   through 0, 80 and 200 ms of inserted silence between clips, using the same
   gap throughout one recording. End a recording as soon as it reaches the
   next threshold in the cycle 16, 20, 25 and 30 seconds. Join labels with
   spaces. Stop at 36 recordings per corpus or the last complete group.
3. On joined rows score the longest standalone sequence of 3–24 ASCII letters
   in the transcript, taking the last on a tie. This includes ordinary words.
   Omit whole rows containing `[UNK]` after grouping. Run each manifest with
   `kotovox-voice --bench FILE --stock --stream`.

Release builds used four inference threads on six physical cores sharing
one L3 cache. The tail columns time only the last decode. All rows produced
some alphanumeric output, including rows with missing words.

| Set | FLEURS + ASCEND | Edits / characters | Deletions | All-Han edits / characters | Exact targets | Tail median / P95, ms |
|---|---:|---:|---:|---:|---:|---:|
| Dev, short | 64 + 61 | 338/3,579 | 157 | 74/1,742 | — | 87.88 / 196.15 |
| Dev, joined | 33 + 19 | 411/5,741 | 133 | 39/1,664 | 15/26 | 169.83 / 398.58 |
| Test, short | 64 + 62 | 410/3,772 | 187 | 66/1,680 | — | 76.07 / 186.94 |
| Test, joined | 36 + 25 | 542/6,889 | 198 | 26/974 | 22/38 | 173.09 / 342.09 |

The dev run used `d62c895` and the test run used `a985539`. Character edit
counts matched the earlier runs on these same sets. The longest test tail
was 745 ms. Short and joined recordings use different material and may
include multiple speakers. Comparing the rows cannot isolate the effect of
duration on recognition accuracy.

An earlier cut at a confirmed sentence end brought the median and P95 of
one joined dev run down from 187/396 ms to 144/318 ms. It also increased
the error count from 411 to 412. On a separate local set of 24 long
recordings, three normalized outputs changed and total final decode time
fell only from 4,480 to 4,459 ms. Without independent transcripts for
those three, the earlier cut remains disabled.

At `56c4173` the spectral calculation started reusing the same window
layout and the ordered roots of each Fourier stage. On the first ten seconds
of the first joined FLEURS dev clip, four batches of 24 iterations measured
3.71–3.79 ms before and 2.11–2.14 ms after in a standalone optimized Rust
build. The generic and locally optimized builds each matched the original
implementation bit for bit across 80,472,720 band values. The comparison
used the four sets above, each waveform shortened by 83 samples as a second
input, and the first 0–1,299 samples of the first file in each set. Only
feature calculation was timed.

#### Reusing long speech previews

With one-second previews, time from the last complete preview to the
answer can jump even when the audio at the end is short. In one joined
development recording (28.13 seconds) a change of context discarded
paths the next preview needed. The final search alone evaluated 1,131
new prefixes. Inspect this by comparing `Llama::evaluated()`
before and after each decode, outside the timed region.

We tried four configurations on the 52 joined development recordings,
1,349 previews and 52 final calls. A temporary release build counted prefixes and timed
the same final decode as `--bench FILE --stock --stream`. Split odd
and even rows across separate sets of four physical cores on one L3
cache. Reverse the order of the builds between the sets of cores.
All builds had identical final transcripts, 411 errors in 5,741
characters. These measurements include concurrent CPU work.

| Prototype | Tail P95 ms | Maximum ms |
|---|---:|---:|
| Original, 1,024 states | 572 | 1,864 |
| Retain other contexts within 1,024 | 549 | 1,232 |
| Retain them within 2,048, roll at the same point | 515 | 827 |
| Allow 2,048, roll later | 531 | 703 |

We then selected joined development rows 1–4 as controls and 10, 19,
21 and 30 for cache pressure, numbering from one. Try both empty
context and a synthetic full context (repeat
`我们随时可以改变话题，看看怎样把长句连在一起。` to 128 characters).
With four cores and no other tests on that L3 cache, the fixed larger
cache reduced the maximum on the latter from 1,430 / 1,439 ms to
466 / 472 ms in two runs in opposite order.

The implementation in `3edfe36` starts with the usual 1,024 states.
Allow a second block only when the search would have to restart.
Keep clearing unrelated contexts. An additional 1,024 rows of Evil-1
attention keys and values take 16 MiB. Token scores, working buffers,
allocator behavior and mapped pages also affect resident memory.
There is no change to the typing budget.

For the next check, compare that build with an identical one where
`extend_search` returns the ordinary capacity. In a temporary build,
hash the complete sequence of length-prefixed preview strings and
the final answer separately per clip. Count clips where the respective
digests differ. Measure `VmHWM` at the end of each clip, in a new
process for each set and build. These figures measure the entire voice process
including mapped pages. No changes to the installation are needed.

Run the pressure set once per context and build. Run each of the four
larger sets once per build, four physical cores per process. Start with
the extension disabled for development joined and test short. Reverse
the order on the other two. These larger sets ran concurrently on
separate cores with one shared L3 cache.

| Set | Clips | Previews | Median ms | P95 ms | Maximum ms | Changed previews / finals (clips) | Peak RSS MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| Pressure, empty | 8 | 180 | 357 → 369 | 1262 → 540 | 1262 → 540 | 1 / 0 | 689 → 780 |
| Pressure, full | 8 | 180 | 372 → 394 | 1486 → 496 | 1486 → 496 | 2 / 0 | 698 → 702 |
| Development, short | 125 | 870 | 107 → 114 | 250 → 261 | 368 → 348 | 0 / 0 | 949 → 845 |
| Development, joined | 52 | 1,349 | 223 → 236 | 523 → 560 | 1697 → 759 | 1 / 0 | 1047 → 1056 |
| Test, short | 126 | 862 | 99 → 94 | 259 → 248 | 425 → 332 | 0 / 0 | 862 → 799 |
| Test, joined | 61 | 1,663 | 248 → 249 | 544 → 604 | 1338 → 875 | 1 / 0 | 1120 → 906 |

The extension was used in four development and four test clips, all
joined. The 251 short clips never requested more space. Counting the
whole session, including the previews, the joined searches evaluated
83,827 → 73,856 prefixes in development and 92,006 → 90,469 in test.
All 364 final answers and edit counts matched. The pressure rows
reuse development clips and do not count as new data. Two joined clips
had differences during previewing. In the eight-clip rows P95 is the
maximum. On both larger joined sets the slowest response improved and
P95 got worse. Even the short runs with identical cache use gave
different timings and peaks. These data support targeting the occasional
expensive restart. They do not establish a general P95 improvement.

#### Memory during a pause

A tight replay loop and a real pause between utterances give different
results. In an exploratory GNU/Linux build, read `/proc/self/status`
after dropping the audio and recording on each of the eight pressure
clips with empty context. Without trimming, median RSS was 606 MiB.
Another run measured 547 MiB just before calling `malloc_trim(0)`
and 350 MiB after, taking a median 3.1 ms and a maximum 11.1 ms.
The process peaks were 712 and 720 MiB. Each run used a fresh process
and produced the same final answers. Calling on every answer could
delay a rapid follow-up.

In `8849a54`, the voice helper makes a single request after five quiet
seconds on glibc. To test the actual process, build that change and
its parent in release mode without default features. Run the two
builds in A, B, B, A order on the same four cores with `--play` and
joined development row 10. Request transient vocabulary and acknowledge
each final. Warm up with two seconds of the clip, then play the full
file and release after another 200 ms. Read `VmRSS` 180 ms, 4.4 s and
5.8 s after the answer. Dictate 2.4 s of the same file, cancel a
200 ms recording and dictate the same prefix again without a pause.

| Run | At 180 ms | At 4.4 s | At 5.8 s | First reply after pause, ms | Next reply after cancel, ms |
|---|---:|---:|---:|---:|---:|
| A | 380 MiB | 380 MiB | 380 MiB | 230 | 211 |
| B | 378 MiB | 378 MiB | 352 MiB | 207 | 221 |
| B | 381 MiB | 381 MiB | 354 MiB | 220 | 207 |
| A | 382 MiB | 382 MiB | 382 MiB | 193 | 203 |

Each run returned the same five final strings, including the empty
cancellation. Round the numbers independently. The reply times run
from sending stop until the client reads the final line. They exclude
application drawing. Peak RSS ranged from 530 to 535 MiB. Other
experiments ran concurrently. This checks a single pause on one
machine. The allocator decides how many pages it can release.

### Speech rate and pauses

Use [ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND/tree/737e9800ae31be9932ba8464c80366559bd28424)
at revision `737e9800ae31be9932ba8464c80366559bd28424`. These are
natural conversations. Divide the number of reference Han characters by
the duration of the entire recording, pauses included. A missed word
cannot lower the estimated rate. A pause can. This test does not measure
articulation speed within a word.

1. Read validation for development, then test, in file order. Exclude
   every validation speaker from test. Use single-channel 16 kHz clips
   lasting at least one second. Replace tabs and line breaks with spaces.
   Keep references containing at least eight alphanumeric characters,
   all in U+3400–U+9FFF. Retain only the first occurrence of each
   punctuation- and space-stripped reference across the two splits.
2. Run the two-column manifests with `--bench FILE --stock --stream` on
   `84351c2`. Count substitutions, deletions and insertions together as
   edits. Both rates divide by reference characters. Multiple recordings
   from the same person are correlated.
3. As a separate check, use the three training shards in numeric order.
   Exclude all five earlier speakers and all their reference texts. Remove
   duplicate WAVs and repeated normalized prompts. Apply the same duration
   and Han filters. Score each remaining speaker separately and pool the
   counts. This project used those recordings only for evaluation. Their
   use in pretraining the upstream models is unknown.

| Set | Reference chars/s | Clips | Edits / characters | CER | Deletions | Deletion rate |
|---|---|---:|---:|---:|---:|---:|
| Dev, 3 speakers | <5 | 227 | 272/3,766 | 7.22% | 47 | 1.25% |
| Dev | 5 to <6 | 70 | 141/1,355 | 10.41% | 53 | 3.91% |
| Dev | ≥6 | 40 | 87/772 | 11.27% | 15 | 1.94% |
| Test, 2 speakers | <5 | 139 | 124/2,025 | 6.12% | 18 | 0.89% |
| Test | 5 to <6 | 59 | 79/877 | 9.01% | 8 | 0.91% |
| Test | ≥6 | 38 | 54/571 | 9.46% | 12 | 2.10% |
| Additional, 18 speakers | <5 | 1,556 | 1,451/25,914 | 5.60% | 152 | 0.59% |
| Additional | 5 to <6 | 756 | 844/15,702 | 5.38% | 137 | 0.87% |
| Additional, 16 speakers | ≥6 | 294 | 390/5,444 | 7.16% | 77 | 1.41% |

The additional check had 2,685 edits on 47,060 characters (5.71%).
All 2,606 clips produced some text. Among the ten additional speakers
with at least ten clips in **each** band, nine had a higher deletion
rate in the fastest band than in the slowest. The corresponding means,
giving each speaker equal weight, were 0.72%, 0.98% and 1.75% in
increasing rate order. Seven of ten had a higher overall error rate
in the fastest band. The topics, words and audio quality also vary.
Fast speech remains a priority, particularly missed characters.

We kept the stock decoding weights. A development sweep of 24 settings
including the baseline varied beam width, pruning and the Han reading,
habit and piece scores on the 110 development clips at ≥5 chars/s. Only
one alternative saved at least ten edits without increasing deletions.
It used width 6, Han habit 0 and piece 1.55, keeping reader 0.4.
It gave 218 edits and 64 deletions against 228 and 68. This was a poor
trade on other development material. On the 227 slower clips, errors
fell from 272 to 260 but deletions rose from 47 to 51. On the 52 joined
clips, errors rose from 411 to 435 and deletions from 133 to 143.
On ESC-10 fold 1 it produced text on 8/80 noises compared with 5/80.
We did not tune on the rate test results or adopt this alternative.

#### Rewarding closely spaced sounds

We separately tried 16 changes to the score for character pieces in
verbatim mode. A bonus of 0.35 log units for a noninitial piece within
four encoder steps of its predecessor reduced deletions from 68 to 59 on
the fast development clips. Total errors went from 228 to 225. On the
long development clips, errors rose from 411 to 414 and deletions from
133 to 134. One additional character appeared on noise.

Of the five changes checked on slower speech, joined clips and ESC-10
fold 1, one improved both fast and joined totals without raising errors
or deletions on those controls. Add 0.5 only if the four most recent
emissions of the acoustic path were all at most 12 steps old
and the hypothesis emitted a previous
piece at most four steps ago. Each step is 40 ms. Compare against the
same unmodified streaming decode on each recording. These test splits
had already been measured for the stock system.

| Set | Clips | Edits, stock → trial | Deletions | Clips improved / worsened |
|---|---:|---:|---:|---:|
| Development, ≥5 chars/s | 110 | 228 → 226 | 68 → 63 | 2 / 2 |
| Development, <5 chars/s | 227 | 272 → 272 | 47 → 47 | 0 / 0 |
| Development, joined | 52 | 411 → 409 | 133 → 132 | 1 / 0 |
| Test, ≥5 chars/s | 97 | 133 → 139 | 20 → 19 | 0 / 5 |
| Test, <5 chars/s | 139 | 124 → 124 | 18 → 18 | 0 / 0 |
| Test, joined | 61 | 542 → 537 | 198 → 196 | 2 / 2 |

On ESC-10 folds 2–5, 31/320 clips produced text in both runs, with 825
and 826 inserted characters respectively. The extra insertions on fast
test speech outweighed the single recovered deletion. We left the
shipping scores unchanged and did not evaluate more variants on this
test split.

### Release to application drawing

A separate GTK 3 test timed the application itself. On 29 December we
replayed the same 18 previously authorized recordings from one speaker
(15.02–45.31 seconds, 469.55 seconds in all). These recordings have no
independent reference text. They are private and excluded from the source.

1. Start a fresh private session for each replay. Use Xvfb, a nested niri
   compositor with software rendering, Fcitx and a GTK 3 Wayland entry.
   Limit the test to eight physical cores sharing one L3 cache. Use a fresh
   state directory. Run the same `a985539` plugin in both conditions.
2. Substitute `kotovox-voice --play FILE` for the microphone helper.
   Compare native release helpers with four inference threads. Alternate
   which build runs first for each recording. Keep the actual preview
   schedule, key handling, IPC and text submission.
3. Hold right Alt for the WAV duration minus 60 ms, within the capture
   tail. Start a monotonic timer immediately before generating key release
   on the **isolated** display. Wait for nonempty text. Record the entry's
   `changed` signal, the following `draw`, then the frame clock's
   `after-paint`. Report elapsed times without logging the entered text.

| Helper | Entry change, median | After paint, median | After paint, P95 | Painted within 250 ms |
|---|---:|---:|---:|---:|
| `d633af0` | 164.21 ms | 165.18 ms | 321.49 ms | 12/18 |
| `a985539` | 139.38 ms | 140.40 ms | 298.06 ms | 13/18 |

With 18 samples, nearest-rank P95 equals the maximum. The largest paired
change was 233 to 9 ms on one clip. A finished preview can make release
nearly instant. Other clips took longer in the newer build. Release
alignment, CPU contention and the compositor can all affect the result.
No speedup is guaranteed. This test excludes microphone startup, hardware
key delivery, physical display scanout and the correctness of the words.
`--samples timing` stops earlier, at return from Fcitx submission.

### Historical speech comparison

The following comparison dates to the decoder change at `d7c8392`. It predates
verbatim mode and `--stock`. Its scoring, vocabulary and hesitation handling
differ from the current CLI. Keep these results separate from new measurements.

### Test recordings

None of this material is part of Kotovox. Development and test data come from different speakers or
different sentences. All decisions were made on the development data.

| Name | What it is | Development | Test |
|---|---|---:|---:|
| Read | [FLEURS](https://huggingface.co/datasets/google/fleurs) in Mandarin, partly with numbers and foreign names | 150 | 199 |
| Developer talk | Our own sentences in synthetic voices ([ZipVoice](https://github.com/k2-fsa/ZipVoice) and [Kokoro](https://huggingface.co/hexgrad/Kokoro-82M)), clean and as heard through a Bluetooth headset in a noisy room | 390 | 380 |
| Conversation | [ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND): spontaneous talk in Hong Kong, in Chinese, English and both at once | 1,061 | 1,127 |
| Long | Consecutive recordings from the sets above, joined with short pauses to about 40 seconds | 39 | 37 |
| Pauses | Two or three of them with up to four seconds before, between and after, in noise that never stops | 96 | 96 |
| Nothing | Fans, clicks and breathing for up to 23 seconds, and pauses from real recordings | 324 | 378 |

The error rate counts one Chinese character or one English word as a unit. Case, punctuation and
hesitations do not count, and a fragment that is said twice counts once, except in the group of
hesitations, where everything counts.

### Results on the test recordings

The installed version `20cf4d9` used the same speech model through sherpa-onnx with expected words,
and removed hesitations from the finished text. Both versions got the same list of eleven names,
and the new one also looked up the names on this computer, as it always does.

| Test recordings | `20cf4d9` | `d7c8392` | Better / worse |
|---|---:|---:|---:|
| Read and developer talk, all | 6.89% | **5.19%** | 126 / 24 |
| – clean / headset | 3.90 / 7.97% | 2.81 / 6.42% | |
| – with hesitations and false starts | 19.86% | 3.90% | |
| – words that sound like others | 25.96% | 12.50% | |
| – with project names; names right | 19.71%; 18 of 36 | 9.49%; 24 of 36 | |
| – with English terms | 23.68% | 22.97% | |
| – read Mandarin / with numbers and names | 3.06 / 8.15% | 2.27 / 7.55% | |
| Pauses | 4.95% | **3.88%** | 29 / 3 |
| Long | 5.77% | 5.13% | 19 / 5 |
| Conversation, all | 10.25% | 10.09% | 94 / 96 |
| – Chinese / both / English | 7.89 / 10.06 / 20.49% | 8.01 / 9.58 / 20.76% | |

The first gain and the one with pauses are certain, the one for long recordings is likely, and
conversations are the same as before. In 95% of random selections of these recordings, the
differences are between −2.13 and −1.29, −1.56 and −0.63, −1.26 and +0.08, and −0.54 and +0.24.

| What the error rate does not show | `20cf4d9` | `d7c8392` |
|---|---:|---:|
| "Um" or 呃 next to other words, in conversations | 132 | 0 |
| Something written although nobody spoke | 13 of 378 | 3 of 378 |
| Nothing written for a single word | 0 of 138 | 1 of 138 |
| Ends of sentences right, in long recordings | 135 of 162 | 140 of 163 |
| Full stops inside a sentence | 5 | 1 |

Nobody has measured the voice and the microphone of a real user yet.

These recordings were scored five times, so the numbers are not quite as innocent as those of a
single run. Each time the reason for a change was then found and tested on development data only:

1. Conversations were worse than before (10.70%), most of all in English. The model had been told
   that a blank came before the first word, but was trained with nothing there. And the piece `▁`,
   which only starts a word, was taken for a control symbol, although the model needs it before
   capital letters, as in "Hong Kong".
2. The errors were as they are now. But noise without any speech, which no set contained until then,
   was turned into "You can't be a transcription." in 21 of 60 development recordings.
3. Nothing had changed for speech. But "uh" was still written, because the model spells it.
4. The tables above, with a word in one recording without speech instead of three.
5. Soft voices were lost, see below. After that, 2,351 of all 2,355 texts were the same as before.
   Two snippets of 0.4 seconds, cut out between two words, now become "No." and "Yeah."

### What each part is worth

All development recordings with speech, 1,601 without the long ones. Every row leaves out one part:

| Search | Errors |
|---|---:|
| Everything | **8.07%** |
| Without the typing model | 9.38% |
| With the speech model's own reading habits | 8.33% |
| Without leaving out hesitations and false starts | 8.31% |
| Without names | 8.26%, and 1 of 34 names right instead of 23 |
| Without the rule that most words have to be explained | 8.08%, and half a sentence lost |
| Told that a blank came first | 8.36% |
| Without the piece `▁` | 8.17% |
| The speech model alone | 8.88% |

- **The balance is not delicate.** Changing any single weight by a quarter gives between 7.98 and
  8.16%. A beam of twelve instead of eight gains 0.02 and takes half as much time again.
- **Names** may differ in up to 0.24 of their sounds:

  | Limit | Right, of 34 | Written by mistake |
  |---:|---:|---:|
  | 0.21 | 19 | 8 |
  | 0.24 | 23 | 8 |
  | 0.27 | 24 | 28 |
  | 0.30 | 25 | 36 |

- **What was said before**: with the last two sentences as they were recognized, conversations go
  from 9.47 to 9.25%. The table above does not use this.
- **Something was said** when 1.0 speaks against silence, in natural logs, of which 0.7 are left
  after each step of 40 ms. In 95% of the recordings of noise and pauses it never gets above 0.54.
  In 95% of the others the clearest word gets above 2.5.
- **No use**: rewarding English words by length, letting the better of both models judge each
  English word, choosing the final text by its average, technical words that are misheard, silence
  before the first word, and a better filter for the sample rate of the microphone (3.26 and 3.39%).

### Soft voices and quiet microphones

57 test recordings of developer talk at lower volumes, replayed with `--play` in real time. The
level is the average of a whole recording:

| Average level | Nothing written, `20cf4d9` | `d7c8392` | Errors, `20cf4d9` | `d7c8392` |
|---:|---:|---:|---:|---:|
| −25 dB | 0 | 0 | 5.1% | 3.7% |
| −56 dB | 0 | 0 | 5.5% | 4.2% |
| −65 dB | 24 | 0 | 43.5% | 4.1% |
| −76 dB | 56 | 0 | 98.4% | 3.9% |
| −85 dB | 57 | 0 | 100% | 7.3% |

`20cf4d9` took everything below −60 dB for silence. Now only digital silence is, below −90 dB. If
the loudest tenth of a second is below −50 dB, the recording is made louder until it is there. On
the development recordings, soft speech was recognized equally well with −50 and −35 dB. But at five
different volumes, words were found in 2 of 1,620 recordings of noise with −50 dB, and in 12 with
−35 dB. A knock against the microphone before the soft voice does no harm to the end of the text.

### Previews

While somebody speaks, everything since the last settled sentence is heard again and again, but a
pause is not. In the end the text has to be the same as if it had been heard only once. Replayed in
steps of 0.47 s, this is true for all 1,127 test conversations and for 197 of the 199 read
recordings. The 37 long ones are settled in parts, so 19 of them differ, but they are as good as at
once (4.97 and 5.05% errors), and no end is missing.

A preview can cut a word in half, and the model does not write it then. So the last 0.35 s are only
done when a pause follows them. Without this rule, 2,385 replays of development conversations lost
12 endings, and 105 differed. Now none does.

### Long speech

The model writes a word 0.15 s after the pause behind it begins (median of 54, 90% between −0.05 and
0.35 s), its punctuation mark after 0.36 s, and the next word 0.31 s after that really began
(0.10 to 0.54 s). The two limits in `recording.rs` come from here.

The 39 long development recordings had 6.00% errors with `20cf4d9`, which cut them at the quietest
quarter of a second, and have 4.63% now. Cutting there would do as well by this number, but it put
full stops into the middle of sentences. The speech model fails with more than 40 seconds at once.

### Time and memory

Replayed with `--play` in real time on the CPU above, four workers, as the add-on does it:

| | `20cf4d9` | `d7c8392` |
|---|---:|---:|
| Text after releasing the key, 8.6 s, released with the last word | 242–248 ms | 176–240 ms |
| The same, released 0.4 s later | 241–248 ms | 120–124 ms |
| The same after 57 s | 390–400 ms | 75–279 ms |
| First words on the screen, 8.6 s | 421–801 ms | 435–453 ms |
| Processor time for four recordings of 8.6 s / 57 s | 44 / 383 s | 18 / 164 s |
| Memory in use after four recordings of 57 s | 642 MB | 444–566 MB |
| Program | 32.9 MB | 5.1 MB |

About 120 ms of that is the time for which the microphone stays open to catch the last sound.

### Learning

In an isolated Fcitx session, a clip was replayed, the wrong word was corrected with the
editing keys and the line was sent. Then the clip was replayed again:

| Heard | Meant | How the application behaves | Right afterwards |
|---|---|---|---:|
| Quinbox | QuenVox | like a terminal, says nothing about its text | 2 of 2 |
| Cloud code | Claude Code | the same | 2 of 2 |
| Lapour, LoFour | LumaForge | reports its text | 5 of 6 |

In a list of invented corrections, these were learned after one time: code box → kotovox,
游览器 → 浏览器, 缓村 → 缓存, 现成 → 线程, 诺克塔利亚 → noctalia. These took two: kodo → kotovox,
nero → niri, 扣子 → Codex. These were rightly not learned: 今天 → 明天, 页面 → 界面, 他的 → 她的,
Docker → Podman, Monday → Sunday.

### Learning two uses of the same sound

This is a controlled spelling test with synthetic audio and simulated edits.
It measures the result **given a correction**, not the chance that a human will
notice an error, that an application exposes it, or that a microphone hears it.
The score requires the entire English span, including case and spaces, to match.

Development used 12 project examples, 48 variations and then a separate set of
72 sentences with six invented names. On the last development set, after two
opposite edits, the earlier decoder got 24/36 names and 22/36 literal phrases.
The first contextual version got 33 and 17. Requiring the same pronunciation
distance in both directions gave 33 and 32. We froze the context weight at 2
and the reverse threshold at −0.45 before the following test.

For each new pair, simulate a dictation ending in `接下来。`, move the cursor,
replace the phrase after `帮我打开` with the name and press Enter. Then restore
the two English words after `请拼写英文` the same way. Supply both halves of the
field at Enter, save through Session and reload the combined six memories.
No personal word list. The control uses the same edits with commit `f1cb6a4`.

| Held-out cases, 72 clips | Name / 36 | Literal / 36 | Literal changed to the name |
|---|---:|---:|---:|
| Earlier decoder, no corrections | 0 | 10 | 0 |
| Earlier decoder, name preference only | 36 | 0 | 35 |
| Contextual, one name correction | 36 | 0 | 35 |
| Earlier decoder, both corrections | 3 | 22 | 6 |
| Contextual, both corrections | 36 | 28 | 0 |

Generate each literal phrase with [Kokoro](https://huggingface.co/hexgrad/Kokoro-82M-v1.1-zh)
at voice/speed 5/1.10, 16/1.00 and 42/1.05. Insert it between spaces in
`帮我打开 … 看一下。`, `今天打开 … 更新一下。`, `请拼写英文 … 两个单词。` and
`这里拼写英文 … 中间留空格。`. The first two expect the name. The pairs are
red stone/RedStoan, safe flow/SafeFlo, clear tree/KlearTree, white frost/WyteFrost,
lake port/LakePorte and wind mill/WyndMill. Seven literal failures included a
duplicated final word. A single correction still overgeneralizes in this test.

We then used this set for debugging. The decoder could turn a prefix into the
full phrase before hearing the remaining word. Rejecting this specific partial
match kept the earlier development set at 65/72 and gave 71/72 on the replay,
including all 36 names. This replay is no longer an independent evaluation.
The remaining error transcribed `white frost` as `y brush`.

We also held out another six pairs (north wind/NorthWynd, quick sand/KwikSand,
slow wave/SloWave, moon rise/MoonRyse, stone bridge/StoanBridge and star light/StarLyte).
Kokoro voice/speed settings were 0/1.04, 11/1.07 and 40/0.98. Each voice spoke six
frames per pair. After edits following `今天启动` and `输入的单词是`, `f1cb6a4` got
13/54 names and 53/54 literal phrases. The contextual version at `6845a6b` got
54/54 names and 36/54 phrases. It got both familiar frames and the variants
`帮我启动` and `这两个单词是` right. All 18 errors were in the new literal frame
`用英文写下`. This split tests six frames, not 108 different linguistic contexts.

The two unfamiliar frames both ended in 下. With the original pooled embeddings,
teaching `请用英文写下` fixed those 18 cases but lost 18 after `麻烦查一下`.
One further project edit after `现在查一下` moved the error back. We used these
cases to debug interference and added position-sensitive adjacent characters
to the preference features. On replay the new version got 54, 90, 108 and
108 of the 108 clips after edits one through four respectively. This replay
measures retention, not generalization to new speakers. The earlier 72-clip sets
remained at 65 and 71 exact matches after their two corrections.

To isolate this effect from recognition, we also tested context decisions with
12 sets of short prefixes for development and 12 more for evaluation. Each set
had two project and two literal contexts, plus one rephrasing of each. Train in
four orders, starting with a project correction. For each order, score the first
two rephrasings after two edits and all eight phrases after four edits (480
decisions per split). In this earlier version a decision was literal if the
signed score was below −0.45. The [current comparison](#context-and-field-memory)
uses the same original phrases and adds a test across groups.
The development split selected a pair weight of 2, a recency discount of 0.78
and a positional stride of 13. Correct decisions increased from 431 to 459 on
development and from 426 to 447 on evaluation. These are decisions over known
word pairs, not end-to-end transcriptions.

For first use, replaying 12 project clips with no learned aliases exposed five
lowercase project spellings. Using a matching installed display name fixed their
case. Adding the nearby-word bonus too changed an ordinary phrase into the name,
so the registration supplies spelling only. Of nine project clips and three literal
controls, five and two now match exactly. After `code box` → `Kotovox` after
`请打开` and the reverse edit after `请输入英文`, eight and two match. A spelling
on disk cannot resolve an acoustic confusion on its own.

Finally we exercised the installed Fcitx library and installed voice helper together
in a private D-Bus session with a fresh profile. A test launcher supplied each WAV
through `--play`. An input client held and released right Alt and read CommitString.
It then reported a replacement with the cursor inside the word and sent Return.
These are actual commits for two synthetic recordings with the same spoken alias.

| Recording | Before its correction | After its correction |
|---|---|---|
| Project | 请把code box的日志给我看一下。 | 请把Kotovox的日志给我看一下。 |
| Literal phrase | 请输入英文Kotovox这两个词。 | 请输入英文code box这两个词。 |

Replaying the project after the reverse edit still produced `Kotovox`. We checked
the isolated preference file for the contested pair and the absence of both
surrounding sentences. In that same client, switching to repair, sherpa, qwen and
back to kotovox worked without restarting the input method. Punctuation can differ
from a file transcription when the field supplies preceding text.

### Comparing Linux speech engines

These comparisons describe the archived multi-engine build at `161aba8`.
See the [installation options](../README.md#install) for the available modes.
The old selection flags no longer exist in the installed helper.

All three options processed the same WAV files through that build's audio path.
`sherpa` uses the earlier X-ASR decoder from `20cf4d9` with its original beam and
word scores. `qwen` uses Qwen3-ASR 0.6B int8 with automatic language detection.
`kotovox` uses X-ASR, rten and Evil-1. All had empty personal lists and history.
Kotovox still sees the installed system names. No thresholds were chosen on the test split.

| [ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND) split | Clips | Reference characters | Kotovox | sherpa | qwen |
|---|---:|---:|---:|---:|---:|
| Validation | 228 | 6,745 | 14.62% | 14.35% | 18.18% |
| Test | 379 | 9,684 | 11.18% | 11.40% | 16.80% |

These are **character** error rates from `--bench`. They use a different unit
from the conversation results above. At dataset revision
`737e9800ae31be9932ba8464c80366559bd28424`, select every reference with at least
one character in U+3400–U+9FFF and one ASCII letter. Use the supplied recording
and transcript as the two TSV fields. Choose each engine with `--engine` before
running `--bench`. The engines were run concurrently, so timings are excluded.
None of the files includes this user's voice or microphone conditions.

After making the spelling cache distinguish homophones, we replayed the 379 test
clips with empty profile and desktop folders against `f1cb6a4`. Two English
prefixes around the same product name changed. The previous build made 1,083
errors and the contextual build made 1,088 (11.24%). This is a small regression
in ordinary dictation, independent of the gains with personal corrections.

As an integration check, one running helper heard a synthetic 2.8 s utterance
four times via `--play`, with a cancelled recording between trials. It returned
the spellings kotovox, Protovox, ProtoBox and kotovox after switching from Kotovox
to sherpa, then qwen and back. An unavailable model left the previous choice intact.

### Explicit self-corrections on a CPU

Historical experiment (the optional Repair verifier and Chime adapter were
later removed). The original repair trial checked the same final transcript as
Kotovox. Its five short text verifier examples
all passed on a Ryzen 9 9955HX with
four worker threads. Loading and checking the files plus preparing the fixed
prefix took 1.06 s. Checking each warm example took 303–366 ms.

We also synthesized two disjoint sets with the same Kokoro model as above.
Each included eight intended corrections and eight controls spoken by three
voices. We replayed the audio through both `--engine kotovox` and `--engine repair`
with `--file`, then compared the complete output, including punctuation.

| Set | Voice IDs and rates | Changed / 24 corrections | Exact target / 24 | Changes / 24 controls |
|---|---|---:|---:|---:|
| Development | 1/1.00, 9/1.12, 45/0.98 | 16 | 12 | 0 |
| Held out | 3/1.02, 16/1.08, 46/0.98 | 17 | 17 | 0 |

During development, allowing a missing second comma and two adjacent revised
characters with a matching anchor raised the number of edits from 13 to 16.
The held-out corrections covered departure and meeting times, a weekday, a
ticket count, two changes of city and a recipient. The controls covered
disagreement, ordinary dates, deliberate repetition, technical terms and
multiple restarts. The verifier abstained on seven corrections. Two involved
the recognizer spelling the cue as `不兑`. Zero changes to the controls means
the verifier left recognition alone, even where recognition was wrong. These
are synthetic checks of a narrow trial, not estimates for natural conversation.

In one long-lived helper, replaying the same WAV through `--play` while cycling
Kotovox → repair → sherpa → Qwen3-ASR → Kotovox produced five final results.
Only repair shortened `今天下午三点，不对，四点。` to `今天下午四点。`. Each
cancellation returned an empty final. A damaged adapter installation refused
selection and a tokenizer removed after selection preserved the raw result.

### Repair on Linux

The single-engine build at `336d8e0` ran X-ASR and Evil-1 on the CPU, then conditionally
checked one deletion with Qwen3-1.7B and Chime v16. It did not load Qwen3-ASR.
The earlier four-way build and the new executable used the same files for
their shared models. No search weights, user preferences or model precision
changed in this comparison.

On the same machine as above, use four workers, release LTO and a fresh home,
state directory and runtime directory. Replay a 2.17 s ordinary sentence
(`今天下午四点去开会。`) followed by two plays of the same 2.69 s correction
(`今天下午三点，不对，四点。`). Both are synthetic Kokoro v1.1 int8 samples
with voice 3 and speed 1.02. Run each sequence in a fresh helper, three times.
Use `--play` and replace the WAV between recordings. Send `start`, then `stop`
35 ms beyond the end of the file. Keep the process open. After the final reply,
allow 300 ms for cleanup and read `Rss` from `/proc/PID/smaps_rollup` and
`VmHWM` from `/proc/PID/status`. Report medians in MiB. The helpers ran in a
private PID and network namespace, without a microphone or desktop history.

| Voice helper | After ordinary speech | After first correction | After repeat | High-water mark |
|---|---:|---:|---:|---:|
| Previous sherpa | 334 | 335 | 359 | 359 |
| Previous Kotovox | 362 | 367 | 363 | 411 |
| Previous Qwen3-ASR | 1,401 | 1,442 | 1,435 | 1,538 |
| Previous repair | 360 | 1,605 | 1,621 | 1,621 |
| Repair at `336d8e0` | 335 | 423 | 438 | 1,427 |

Only the two repair builds returned `今天下午四点。` both times. Median
stop-to-final times were 120 / 1,347 / 395 ms for the previous repair build
and 120 / 1,467 / 423 ms for `336d8e0`. The first correction includes
integrity checks and setup. Three replays illustrate memory behavior, not a
latency guarantee or a speech quality benchmark. Longer recordings and
concurrent CPU work can change the result.

The new helper maps the verified checkpoint read-only, expands the affine
parameters of one matrix at a time, and releases mapped pages after a check.
This reduces resident memory between edits. Linux can still keep the file in
its reclaimable cache. RSS includes shared pages, so do not add these values
to the whole Fcitx process to estimate private memory.

The voice binary shrank from 35.81 to 5.08 MiB. The X-ASR files take
166.86 MiB. The text model uses 923.23 MiB, the separate adapter 16.65 MiB
and their vocabulary and notices about 4.26 MiB. Including typing and the
compiled dictionary, installed files total about 1.19 GiB without build caches.

## Original typing examples

Keep the literal tabs. The columns are category, mode, unused marker, context,
typed keys and expected text.

```tsv
daily	full	-		chufanglidelanbeizisuile	厨房里的蓝杯子碎了
daily	full	-		wobaweijinfangzaishufangle	我把围巾放在书房了
daily	full	-		xiaomaoyoupaodaochuangtaishangle	小猫又跑到窗台上了
daily	full	-		xingqisandefenghenliangkuai	星期三的风很凉快
daily	full	-		qingbajibenkongbaidebijibendailai	请把几本空白的笔记本带来
daily	full	-		muwuhoumianyoupianzhulin	木屋后面有片竹林
daily	full	-		bajiaziwangzuonuoyidian	把架子往左挪一点
daily	full	-		wozailukoudengniwufenzhong	我在路口等你五分钟
daily	full	-		xiayushibiekaichuang	下雨时别开窗
daily	full	-		heshangdexiaochuanmanmankaoanle	河上的小船慢慢靠岸了
daily	full	-		xiangjiaoqiepianfangjinsuannaili	香蕉切片放进酸奶里
daily	full	-		baisehezijiuzaizhuozixiamian	白色盒子就在桌子下面
mixed	full	-		yongRustxiegewenduji	用Rust写个温度计
mixed	full	-		bajieguocunchengCSV	把结果存成CSV
mixed	full	-		qingyongSQLitebaocunzhexiejilu	请用SQLite保存这些记录
mixed	full	-		zhegeAPIxuyaofenye	这个API需要分页
mixed	full	-		baGitHubdizhipeizhidaozheli	把GitHub地址配置到这里
mixed	full	-		chongqiyixiaDockerzaishi	重启一下Docker再试
mixed	full	-		baJSONzhuanchengTOML	把JSON转成TOML
mixed	full	-		qinggeizhegebranchgaigemingzi	请给这个branch改个名字
mixed	full	-		wozaiLinuxshangbianyizhegegongcheng	我在Linux上编译这个工程
mixed	full	-		kaiyigeissuejiluzhegewenti	开一个issue记录这个问题
mixed	full	-		yongMarkdownxiediyiye	用Markdown写第一页
mixed	full	-		baCPUwendufangzaizuobian	把CPU温度放在左边
slip	full	-		putoajiuzaibingxiangli	葡萄就在冰箱里
slip	full	-		mignzaoshoudaobaoguo	明早收到包裹
slip	full	-		baisezhuoozi	白色桌子
slip	full	-		wojintainbujiaban	我今天不加班
slip	full	-		qingbangwoguandneg	请帮我关灯
slip	full	-		ditieezhanchukou	地铁站出口
slip	full	-		qignbamenguanhao	请把门关好
slip	full	-		jintainyouxiaoyu	今天有小雨
context	full	-	书签栏里有个 Velquar，	dakaiVelquar	打开Velquar
context	full	-	台灯叫 QuenVox，	guanbiquenvox	关闭QuenVox
context	full	-	今天去博物馆，	wozuoditiequ	我坐地铁去
context	full	-	桌上有三张演出票，	nixiangqukanma	你想去看吗
boundary	full	-		mingtianquxi'an	明天去西安
boundary	full	-		zhegebu'anquan	这个不安全
boundary	full	-		shi'er'yue	十二月
boundary	full	-		womenqukanhai'ou	我们去看海鸥
```

## Eight-turn vocabulary and release timing

For a reproducible vocabulary check, run `cargo test -p kotovox-core topic`.
The cases use invented names, repeated Chinese terms, corrections, a field
change, expiry and the eight-turn limit. The tests need no microphone.

For a local integration check, supply the same name in turns one and six.
Fill turn eight with unrelated text long enough to push the name out of the
128-character prefix. Collect hints 100 times with the installed dictionary.
The 95th percentile was 0.25–0.28 ms across runs on the development machine.
This measures hint collection alone. In a private replay with saved spellings
disabled, the additional terms recovered a two-word phrase in a short clip.
They still missed two of three occurrences in a longer clip. Enabling the
explicit phrase preference recovered all three. This is a targeted regression
check with synthetic prior turns. The clips have no independent reference
transcripts and cannot establish a general recognition rate.

To exercise release during speech, send stop before the final quiet interval
of an eight-second clip in `--play`. Three passes with the previous helper
took 274, 276 and 371 ms to final. Skipping the disposable last preview took
259, 254 and 269 ms at the same release point. Normalized edit distance to the
original submission was one on all six passes. This check predates the
signal meter update. Timing varies with preview scheduling.

## Short names and verbatim dictation

**Development set.** Two private Mandarin clips (18.3 and 15.7 seconds)
exposed a rare two-character model name dropping out of the speech beam.
The previous build (`9eb7f26`) produced 千万大模型 in both timed replays.
In addition to those clips we used text examples involving a model name,
numbers, a spacecraft and a day followed by the verb 问. Keep one character
fixed and allow at most one differing phone in the other character. Compare
the spellings in Evil-1 using up to three following characters. Gains below
are in natural log units.

- Require a left boundary score above −3 when changing the first character.
  Protect adjacent numerals. With a topic or spelling cue, require a positive
  phrase gain and a continuation gain above 1.5. An adjacent Latin label
  with independent evidence for the spelling allows a continuation above −3.
- Without a cue, require gains above 3 and 6 respectively, with the original
  name initially more likely. Trying a unique dictionary homophone at the
  start of the next word must also improve that continuation by more than 6
  and the combined phrase by more than 3.

Both clips produced 千问大模型 in each of nine hint configurations, including
an empty context, a competing topic, a saved correction and a cursor prefix.
These 18 checks reuse two recordings and measure only the target span.

**Separate checks.** After setting the thresholds, an additional 52 text
cases ran through the spelling step with the installed dictionary and
Evil-1. All six intended changes and 46 unchanged examples matched. The
latter included amounts, warnings, date boundaries, numbered missions,
identifiers and spoken restarts. These checks bypass the microphone and
acoustic model. In a file-mode comparison of 74 private clips with the same
saved vocabulary, one character changed in one development clip, at the
intended location. The four new clips held aside for this comparison were
unchanged. The corpus lacks independent transcripts, so these counts measure
output changes only.

**Elapsed time.** Two passes in opposite build order, four inference threads,
release builds, summing per-file decode times reported by `--file`.
Model load and audio capture are excluded.

| Build | First pass | Second pass |
|---|---:|---:|
| Previous generic build | 25.777 s | 26.100 s |
| Revised generic build | 25.616 s | 25.528 s |
| Revised local build with `-C target-cpu=native` | 22.553 s | 22.779 s |

The two revised builds returned identical text. Local compilation reduced
elapsed decoding time by 11–12% on this machine. Keep generic builds for
distribution. Prepacking the encoder cost about 142 MiB of additional
resident memory for about 7 ms saved per 12 seconds. Earlier segmentation
at commas changed five normalized characters on a long clip in an 18-clip
experiment. Neither change shipped.

**Release timing.** Replay six clips with `--play`, supply the preceding
submission as cursor context, send stop at the recorded key duration and
time the final reply at the client. In one pass the previous build took
200, 90, 343, 251, 108 and 0 ms. The local build took 139, 0, 403, 120,
127 and 0 ms in the same clip order. Zero means less than a millisecond
at this precision when the preview was reusable. A second run of the
34.5-second clip took 619 ms. Timing varies with preview scheduling,
especially while the encoder is busy. This measures the helper response
only. Rendering in the application and microphone wake-up are separate.

**Release during a short pause.** A further real-time pass reached 657 ms
on the long clip. A preview could have started after the noise gate closed
but before the final word had settled. In this interval even a completed
preview cannot be reused. The helper now checks for release during that
preview as it does during continuous speech. If the word is still in
progress, it waits for the incoming sound before restarting recognition.

To isolate the overlap, replay the 20 seconds leading up to release,
scheduling the stop 88–210 ms into recognition of the preceding preview.
Vary which version runs first. In eight paired trials the median for
`2445544` was 734 ms. With interruption it was 559 ms (range 492–633 ms).
Each pair returned identical text. These are
deliberately overlapping requests on one clip. They do not estimate typical
latency. The microphone-free regression test is
`cargo test -p kotovox-voice release_during_a_preview`.

A separate test shortened the final digital silence to 40 ms in each of
56 eligible files. Twelve normalized transcripts changed. We kept the
original audio and the checks for an unsettled last word and incoming sound.

## Offline repair decision experiment

Historical experiment; the optional Repair mode and `train_repair` example were
later removed from Kotovox. Run originally with installed weights and four CPU
workers from the project root.

```sh
cargo run --offline --locked --release -p kotovox-voice --example train_repair
cargo run --offline --locked --release -p kotovox-voice --example replay_latency -- \
  "$HOME/.local/bin/kotovox-voice" "$CLIP_DIRECTORY"
```

The optional first argument to train_repair names a new private JSON checkpoint.
Neither tool installs a model. The trainer reads no user clips. The replay tool
uses a single explicitly supplied test directory and emits aggregate differences
only. When `timing.json` is present it sends stop at the recorded hold duration,
so any trailing audio can arrive after release. Older samples use the WAV duration.
The tool drains previews throughout playback, then reports the interval from
stop to final. The measurement excludes desktop delivery and display. No original
cursor prefix is replayed. Edit distance against the submission measures repeatability.
Measuring recognition accuracy needs independently checked transcripts.

Each candidate comes from the production single-deletion proposal. A binary
logistic regression uses three 128-dimensional pooled frozen Evil-1 embedding
vectors (start of input, start and end of proposed text), a bias and three
handwritten indicators for questions, contrast and quotation. Fit on 96
template combinations with equal counts of positive and negative targets.
The template combinations can be unnatural. Use 400 full batch updates with
weight decay 0.001. No teacher outputs serve as labels. The control zeroes
embedding dimensions during fitting but computes them at evaluation for equal
work. Scores are decision scores, not calibrated probabilities.

DEV was used for feature design and cutoff selection. Count a false deletion
as five misses, breaking ties toward 0.50. The previous test set was inspected
before adding cutoff selection. Only FRESH was new for this comparison.
Each set deliberately challenges the proposal with eight edits and eight
preserve targets. Some readings are ambiguous. These results cannot estimate
the frequency of errors on ordinary speech. All times cover proposal and
decision only with Evil-1 already loaded. The first Repair call on DEV includes
loading the verifier. The following sets reuse it.

On FRESH, the selected threshold was 0.33. Median time excludes the first
case of the set. The cold Repair call took 1,754 ms on DEV.

| Decision | Correct edits / 8 | False edits / 8 | Exact / 16 | Median µs |
|---|---:|---:|---:|---:|
| Cue control at 0.80 | 6 | 3 | 11 | 17 |
| Linear at 0.80 | 2 | 0 | 10 | 39 |
| Linear at 0.33 | 6 | 3 | 11 | 39 |
| Installed Repair weights | 8 | 8 | 8 | 456,459 |

No evidence of an accuracy gain from frozen embeddings at the selected
operating point. Keep the experimental checkpoint out of the live helper.

## Private teacher labels for proposed edits

Run `cargo run --release --offline --locked -p kotovox-voice --example train_teacher -- TRAIN_ID TEST_ID`
with numeric clip IDs under the local test-samples directory. This experiment
is separate from the single-deletion verifier. Never commit these files.

For each clip, compare the original recognition, submission, a local replay and
the corresponding conversation when available. A teacher provides a conservative
`target.txt` and a `teacher.tsv` alongside `raw.txt`. Start the TSV with
`train` or `test` on its own line. Each remaining row contains the decision
(`accept`, `reject` or `unsure`), a unique source substring and a proposed
replacement, separated by tabs. Leave the replacement empty for deletion.
Mark ambiguous readings unsure. Only accepted edits may change the target.
No additional conversation context needs to be stored. Labels are hypotheses,
not verified transcripts. Split by utterance before fitting.

The trainer checks disjoint anchors, reconstructed targets and duplicate inputs.
A separate 514-parameter logistic head reads frozen Evil-1 projections of the
left and right context, original span and replacement, plus deletion and bias
features. It evaluates supplied proposals only. It cannot produce new edits.
The trainer prints aggregate counts at a fixed 0.8 cutoff and saves a private
`teacher-experiment-*.json` in the state directory. Delete those checkpoints
separately when clearing samples. Neither the plugin nor the helper loads them.

## Local pronunciation learning

This is an opt-in experiment. The spelling memory and both base models stay
the same in the comparison. No personal files are distributed with this project.

A development run used four words from short, independently recorded utterances.
Direct matching of three time-ordered pools of X-ASR features did as well as a
small logistic classifier at retrieving the word in other recordings. One
exploratory threshold missed one of nine transcript matches. Changing the four
enrollment examples recovered all nine for both methods, with an additional
unconfirmed match from the classifier. The transcripts were machine-generated.
They do not establish a recognition accuracy or a ground truth for false alarms.

The shipping implementation keeps the smaller running template. A similarity
floor of 0.75 and a one-point maximum bonus are conservative experimental
settings. Applying the bonus during beam search changed unrelated text in one
case. Restricting the change to existing final alternatives with identical
surrounding text eliminated that difference. In a separate process, 18 paired
replays over three saved corrections gave the same output with and without
the final reranker. These comparisons reuse clips, including enrollment clips.
There is no measured real-world accuracy gain yet. A controlled close-tie test
verifies the ranking change when the matching candidate is available.

### Latency check

One CPU, release build, verbatim mode. The real-time test substituted an existing
recording for the microphone source in a temporary test build. The ordinary
`--play` and `--file` commands do not learn. Ten short recordings ran once in
each order, with learning on and off. Both orders used the same word memory
and included warm and cold starts. The clock ran from writing `stop` to reading
`final`. A completed preview can return immediately. Device wake-up, application
commit and display time are outside this measurement.

| Setting | Trials | Median | P95, nearest rank | Maximum |
|---|---:|---:|---:|---:|
| Off | 20 | 178.6 ms | 213.2 ms | 223.3 ms |
| On | 20 | 176.5 ms | 208.2 ms | 225.4 ms |

A separate throughput check processed 18 recordings totaling 201.57 seconds
twice in alternating order. Total decoding time was 16.72 seconds off and
16.71 seconds on. The differences in these small runs do not establish a
speedup. For future accuracy comparisons, keep the enrollment recordings
separate, use independently labeled later utterances and count both misses
and unwanted changes.

To verify the mechanism without a microphone or private data, run
`cargo test -p kotovox-speech pronunciation`,
`cargo test -p kotovox-core voice_turn` and
`cargo test -p kotovox-voice --no-default-features learning`.

## Context and field memory

The reference for these checks is `14945192c955`. Both builds used the same
dictionary, Evil-1 weights and X-ASR files. For the two public checks install
the typing data and run the following commands. They use no microphone,
personal spelling memory, acoustic templates or saved recordings.

```sh
cargo run --release --locked -p kotovox-voice --no-default-features --example context_check -- --development-only
cargo run --release --locked -p kotovox-voice --no-default-features --example context_check
cargo run --release --locked -p kotovox-voice --no-default-features --example field_check
```

### Choosing between a name and the literal words

The [earlier setup](#learning-two-uses-of-the-same-sound) measures retention
and close rephrasings. An additional check learns four corrections from
one group, then tests the four rephrasings in each of the **other** eleven
groups. The 2,112 decisions per split reuse 48 evaluation prefixes in
different combinations of training group and edit order. They are correlated.
Both splits were used in earlier work on the lexical scorer. The new layer
and recency experiments used the development split. We selected the fourth
layer from the end and a decay of 0.65. The new scorer compares the two
normalized directions, with the previous lexical rule for missing or tied
evidence. See the [decision rule](design.md#learning).

| Split and scorer | Two edits / 96 | Four edits, familiar / 192 | Four edits, varied / 192 | Other groups, names / 1,056 | Other groups, literal / 1,056 | Other groups total / 2,112 |
|---|---:|---:|---:|---:|---:|---:|
| Development, lexical | 95 | 184 | 180 | 1,048 | 58 | 1,106 |
| Development, both | 95 | 192 | 192 | 853 | 923 | 1,776 |
| Evaluation, lexical | 96 | 178 | 173 | 1,054 | 28 | 1,082 |
| Evaluation, both | 96 | 192 | 192 | 918 | 932 | 1,850 |

On the evaluation split, the overall result across groups went from 51.2%
to 87.6%. Preserving the literal words recovered 904 decisions, at the cost
of 136 fewer correct names. A workload consisting almost entirely of project
names can favor the old bias. These measurements cover decisions after
explicit edits. They imply no overall speech recognition accuracy.

`field_check` gives the decoder the same sequence of acoustic pieces for
both readings. It simulates four edits through `Session` with the cursor
inside the replacement, serializes and reads the hints, then decodes twelve
prompts for each of four word pairs. The prefix comes from the field or the
speech pieces. The baseline compiled the prefix checks against the
reference checkout, omitting the later topic loop that needs the new API.
Exact spellings went from 32/48 to 48/48 in each
condition. These are integration cases with some familiar prompts. They
exercise how the model is used in search, with no acoustic recognition error.
The example also switches each pair from the name to the two words and
back to the name. Submit two typed lines per topic, then supply the same
spoken pieces with no spoken prefix. All 12 checks matched the active topic.
Leaving the field cleared the temporary hints and preserved the learned pair.

#### When recognition starts with the name

The older `field_check` held the acoustic pieces at the two ordinary
words such as `rain dock`. Repeat its 12 prefixes for each pair, now
emitting the project name such as `RainDart`. Half the prompts should
keep the name. Half should return the two words after a reverse edit.
The same prefix can be supplied in the field or as acoustic pieces.
Both the dictionary and the typing model are real. All acoustic pieces
here are scripted.

| Version | Keep name, field | Keep name, spoken | Restore words, field | Restore words, spoken |
|---|---:|---:|---:|---:|
| Skip context on an exact name | 24/24 | 24/24 | 0/24 | 0/24 |
| Check context, require a margin below −0.45 | 24/24 | 24/24 | 20/24 | 20/24 |
| Allow a clear reverse on the full name | 24/24 | 24/24 | 24/24 | 22/24 |
| Also protect the adjacent character and limit disputed names to confirmed forms in fresh fields | 24/24 | 24/24 | 24/24 | 24/24 |

The third row allowed margins below −0.10. Without that extra cutoff
the counts were the same. Two loose matches consumed the last character
of 帮我拼写 before the complete name. The final rule uses the existing
0.15 tie margin on an unambiguous, explicitly reversed name and keeps
the normal sound limit. All 382 earlier checks also passed. These
are regression examples used in development. For a separate test
with real speech, see [spelling in fresh fields](#spelling-without-an-active-topic).

### Changing a confirmed choice

Run `context_check` as above. After four explicit edits, reverse one spelling
in exactly one context. Check the new choice and the other three contexts,
then change it back. Repeat independently for each prompt and edit order.
The reserve adds twelve groups of invented prompts after the initial trials.
Scores count decisions. Many reuse a prefix, so they are correlated.

An initial attempt to override the semantic comparison at decode time cost
six of 480 previously correct decisions in the original test. We dropped
it. Moving both summaries also changed unrelated decisions. The retained
update only changes the opposing summary if the correction still loses
or ties after normal averaging. On development, leads of 0.05, 0.10,
0.15 and 0.20 recovered 113, 156, 172 and 180 of 192 rephrasings. We
used 0.20. The original test was already seen during these comparisons.
We used the new reserve only after fixing the update.

Each pair below compares `14ef4d8` with that update, using the same
examples and the same Evil-1 weights, built in separate target directories.

| Group | Reversed, same /192 | Reversed, varied /192 | Other original /576 | Other varied /576 |
|---|---:|---:|---:|---:|
| Development | 4 → 192 | 28 → 180 | 576 → 576 | 572 → 568 |
| Original test | 16 → 192 | 16 → 173 | 576 → 565 | 576 → 565 |
| Reserve | 0 → 192 | 0 → 188 | 576 → 568 | 576 → 564 |

Changing back scored 192/192 throughout. Before reversals the reserve
retained 480/480 on familiar and varied prefixes and 1,772/2,112 across
groups in both builds. The original test stayed at 480/480 before
reversals and moved from 1,850 to 1,851 across groups. A real tradeoff
remains when a correction also moves an unrelated reading.

`field_check` separately sends the edits through the input session,
serializes the resulting preferences and decodes fixed speech pieces
in another field. Both builds kept 48/48 written and 48/48 spoken
prefixes and 12/12 topic changes. Reversals improved from 0/32 to 32/32.
Both kept 32/32 changes back and 192/192 neighboring uses. These checks
exclude acoustic mistakes and do not require recording a speaker.

#### Repeating a capitalization change

Run `field_check` with the installed dictionary and Evil-1. In a fresh
session submit `livemap` → `LiveMap` with the cursor inside the name.
Accept the desired spelling three times. Repeat both steps, then send
the hints through the frontend protocol. Check that only one spelling
was reinforced and the context preference still points one way.

With fixed acoustic pieces, `livemap` produced `LiveMap` with the same
prefix and in a blank field. The nearby spelling `livemaps` was left
alone. After changing the style to `LIVEMAP`, the original prefix
produced the new spelling. These four checks exercise the text and
decoder paths. They give no estimate of microphone accuracy.

Before the fix, two regression tests failed. One lost the learned
spelling after two unchanged submissions. The other marked a second
identical correction as a vote for both readings. The fixed lookup
distinguishes these cases from [restoring a different word](#choosing-between-a-name-and-the-literal-words).
A separate reload test checks the [old saved votes](design.md#learning).

An initial fix could learn a neighbouring word alongside a change
in case. Test `javascript config` → `JavaScript config` and the
reverse. Only the first word should enter personal spelling memory.
Capitalizing the ordinary word in `women work` should leave that
memory empty. Both checks failed with the wider lookup. Keeping a
case-only change on the word itself passes both checks.

### One edit inside a technical phrase

`field_check` also replaces `web coding` with `vibe coding` in a
sentence, with the cursor inside the replacement, then presses Enter.
With the installed dictionary the changed word alone scores 0.275.
The baseline `25a51b3` gives this edit four points, below the eight
needed to reach the speech helper in another field. The confirmed
phrase scores 0.122. The new rule checks that both target words are in
the technical dictionary before giving the phrase nine points. An
isolated edit to `web` still gets four.

With that single correction, both fixed readings returned `vibe coding`.
The control readings `web`, `coding` and `web development` were unchanged.
After explicitly changing back to the original spelling under a different
prefix, both prefixes selected their respective spellings and the longer
control stayed intact. All eight checks passed. The previous 364 decisions
in the same example were unchanged. Unit tests also check separators,
unrelated edits, missing dictionary support and a different name.

### Temporary vocabulary and measurements

Run `cargo test -p kotovox-core topic`, `cargo test -p kotovox-core specification`
and `cargo test -p kotovox-speech quantities`. The fixtures include a typed
line followed by speech, repeated previews, replacement inside a number,
decay, a different field, unknown strengths, conflicting word counts,
different quantities and partial identifiers. The timing of the compact
form stays aligned with the full spoken span.

A separate Fcitx process with a private bus and fresh state replayed one
development recording ten times through the right-Alt and commit paths.
The unit was previously heard as 个字. In an empty field the new build
selected 赫兹. After a manual replacement with a compact unit and Return
with the cursor still inside it, the next commit used the compact spelling.
It was retained after two intervening submissions. With a line asking for
a character count, the same audio kept 个字. A focus change restored the
initial output. Five more checks supplied a matching specification, a
different value, a character-count question, a path containing the value
and a specification with a space. Only the two matching specifications
triggered compact formatting, preserving the space when present. Release
to the Fcitx commit signal took 202–247 ms in this run. The clip informed
development of the unit scoring rule and cannot test its generalization.

### Speaker matching across recordings

For an opt-in offline diagnostic, split 102 existing recordings by capture
order into 65 for development and 37 for later checks. Use a small set of
probe words in the machine transcripts. Keep unique occurrences with usable
timestamps. The early set supplied 239 examples covering 82 spellings.
Compare spans in **different** recordings with the same or a different
spelling. The template check instead updates a running template per word
on early examples and compares subsequent examples with that template.
The later recordings never update it. No real user profile was updated.

| Above 0.75 similarity | Same spelling, old | Same spelling, new | Different spelling, old | Different spelling, new |
|---|---:|---:|---:|---:|
| Development pairs | 41/506 | 49/506 | 0/23,079 | 0/23,079 |
| Later pairs | 41/754 | 46/754 | 0/31,795 | 0/31,795 |
| Development templates | 30/157 | 32/157 | 0/12,564 | 0/12,564 |
| Later templates | 19/143 | 25/143 | 0/12,813 | 0/12,813 |

The 157 development updates to existing templates included 144 accepted
examples. On the later clips, words with a single enrollment matched 1/30
times in both builds. With at least two accepted enrollments the result
went from 18/113 to 24/113. Among the different-spelling comparisons,
99 later template comparisons and 184 later pairs had a phonetic distance
within 25% of the saved spelling's phone count. None cleared the threshold.
This small subset offers limited coverage of confusable words.

The similarity floor stayed at 0.75. Trimming up to two frames per edge
produced a cross-spelling match on development, so the implementation only
tries one frame per edge with a 0.01 penalty per frame. These labels come
from the recognizer itself. Some may be wrong. Most same-spelling examples
still miss the cutoff. A match can affect a transcript only if the corrected
candidate survives in the final beam. This check measures neither word error
rate nor the risk of false matches in everyday use. Private recordings and
features are excluded from this repository.

### When one syllable changes pace

On 29 December we compared fixed thirds with [bounded shifts inside the
word](design.md#optional-pronunciation-learning). Both used the 0.75 cutoff
and the same one-frame edge trims. An earlier experiment allowing more
freedom after a single observation raised cross-spelling matches from one
to three in development. We require two consistent observations, agreement
in all three adjusted bands and a penalty for moving the boundaries.

Use [CAiRE's ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND)
validation and test splits, revision `737e9800ae31be9932ba8464c80366559bd28424`.
Keep utterances at least a second long. Exclude the three development
speakers from the test split, leaving two different speakers. A separate local
check used previously authorized recordings of one speaker in chronological
order. Start a fresh set of templates per speaker and split.

The additional check used all three training shards in order. Exclude
the five speakers above, duplicate WAVs and references without any
alphanumeric characters. Keep the one-second minimum. This selection
includes mixed-language speech, short phrases and repeated text, so it
differs from the [speech rate check](#speech-rate-and-pauses). No speaker
from this group was used to choose the shifts or cutoffs.

To repeat the sound comparison, put one speaker's clips in file order in
a local two-column TSV with no header. Use a path to a 16 kHz mono WAV
(relative to the manifest or absolute), then a reference transcript.
Use a separate invocation for every speaker and split. The test requires
the public dictionary and both base models. It rejects repeated audio,
keeps the eligible traces and simulated templates in RAM and prints only
totals. It never changes an installed profile. Add the counts across runs
before calculating rates.

```sh
export KOTOVOX_DATA="$HOME/.local/share/kotovox"
export KOTOVOX_SPEAKER_TSV=/path/to/one-speaker.tsv
cargo test --locked --release --no-default-features -p kotovox-voice \
    bench::pronunciation::compare_pronunciations -- --exact --ignored --nocapture
```

1. Decode each clip once with stock settings. Keep unique, token-aligned
   two- and three-character Han spans and ASCII words of 3–24 letters with
   a phonetic reading. In ASCEND require the same span in the human reference.
   Keep spellings occurring in at least two recordings by that speaker.
2. Start with the first occurrence. Score each later occurrence against the
   prior template **before** offering it as a simulated confirmation. Apply
   the usual enrollment guards. Keep a template per spelling for this probe.
3. Also compare against up to eight earlier words closest by phonetic
   distance and up to four farthest among those left. Exclude substring
   matches and identical readings. The near subset uses distance below 0.4.

| Split | Usable clips | Same spelling, fixed → shifted | Different spelling, fixed → shifted | Near, fixed → shifted |
|---|---:|---:|---:|---:|
| ASCEND development | 929/929 | 1,166 → 1,230 / 3,929 | 1 → 1 / 47,124 | 0 → 0 / 108 |
| ASCEND test | 952/953 | 1,156 → 1,216 / 4,143 | 2 → 2 / 49,684 | 0 → 0 / 172 |
| ASCEND additional, 18 speakers | 8,353/8,355 | 18,918 → 20,062 / 50,979 | 28 → 33 / 611,640 | 0 → 0 / 2,975 |
| Local development | 80/81 | 386 → 410 / 1,114 | 1 → 1 / 13,368 | 0 → 0 / 40 |
| Local later | 60/60 | 235 → 246 / 743 | 0 → 0 / 8,916 | No eligible pairs |

For durations differing by a factor of at least 1.25 the ASCEND test
matches rose from 561 to 590 of 2,365. Latin word matches rose from 128 to
132 of 510. The two different-spelling matches remain a risk. These
comparisons reuse words and recordings. They test a similarity score on
recoverable spans and assume many more confirmations than ordinary use.
The local labels come from the recognizer. No real profile was updated.
The experiment does not measure how often the correct spelling survives
beam search or how often an application gets the right text.

All 18 additional speakers gained same-spelling matches. For words
whose durations differed by a factor of at least 1.25, the count rose
from 8,325 to 8,962 of 25,842. Latin words rose from 1,072 to 1,151 of
6,932. Four speakers also had more cross-spelling matches, five extra
matches in total. None fell in the subset with distance below 0.4.
All 33 came from the 39,514 pairs sharing at least one Han character.
Neither version matched any of the 380,642 cross-spelling comparisons
involving a Latin word. Identical readings and substring pairs were
excluded in both conditions.

### Corrections on earlier recordings

Repeat the following check separately for each speaker using the same
manifest as the [sound comparison](#when-one-syllable-changes-pace).
Use trusted local files. The test prints aggregate counts and uses
temporary vocabulary, corrections and pronunciation templates in memory.

```sh
cargo test --locked --release --no-default-features -p kotovox-voice \
    learning::practice::evaluate_corrections -- --exact --ignored --nocapture
```

1. Split in file order at half the row count, rounded down. Within a
   speaker keep only the first occurrence of each reference after removing
   punctuation and spaces and folding case. Do this after fixing the boundary.
2. Decode each earlier recording with stock settings and no hints. Simulate
   replacing the submitted text with the reference in a fresh field, then
   pressing Enter. Use the ordinary edit detection and template update rules.
   Freeze spelling hints at the boundary after a helper protocol round trip.
3. Compare stock, frozen spelling hints and those same hints with the
   saved pronunciation templates on later recordings. Keep the text field
   empty and omit desktop hints and topic history in all three conditions.
   Use whole-file recognition. A later reference never updates memory or
   enters a recognition request. If no template is eligible, reuse the same
   result for the last two conditions.
4. Report all differences in returned text and separately count clips with
   fewer or more character errors than the preceding condition. Case,
   punctuation and spacing can change without changing the error count.

The test also explains how often a saved pronunciation could matter.
`eligible` counts recordings that loaded any template. For those pairs,
count the clips whose reference contains the corrected spelling
(`repeated`), the subset whose spelling-only result omits that target
(`missed`), then the subset containing its original mishearing instead
(`alias`). Finally `matched` counts those clearing the sound threshold
against the saved template. Count each clip once per step. These are
literal comparisons ignoring ASCII case and respecting ASCII identifier
boundaries. A missing space or a different annotation can change them.

Separately, `controls` counts clips containing a mishearing in the
spelling-only text without that pair's target in the reference.
`control_matches` counts those clearing the same threshold. A clip can
qualify in both groups for different pairs. The trace comes from the
spelling-only result, after decoding. Actual tie-breaking also requires
distinct readings and a close alternative in the beam. A sound match
alone cannot establish that the final word changed.

The speaker is the unit of separation. The simulated edits include every
transcription difference, including annotation conventions. This puts
more pressure on memory than occasional real corrections. The file order
need not match the original conversation order.

On the three ASCEND development speakers, 457 enrollment recordings
produced 74 feedback events and 68 accepted observations. Across the
464 later clips (9,633 reference characters), stock recognition had
1,229 errors (12.76%). With spelling hints, 9 clips improved and 53
worsened, for 1,411 errors (14.65%). Adding pronunciation templates
left all 464 outputs unchanged. This is the baseline before changing
how the decoder matches remembered phrases.

For the first development speaker, 11 of 66 later texts changed. Ten
had more errors. Each of those ten gained a remembered English phrase
absent from its reference, although the stock text lacked the original
alias as well. With only Chinese corrections or only individually learned
typing words, the 11 texts reverted to their stock results. With the Latin
corrections alone, all 11 changes returned. This isolates the source of
the regression on those examples.

Restricting corrected Latin phrases to the sounds of the target and its
aliases kept the nine improvements and reduced the 53 regressions to 20
on the same three development speakers. Total errors fell from 1,411 to
1,251. For one speaker, 34 of 247 later clips changed and 19 worsened.
Replaying those 34 with just the single-word English corrections gave
17 regressions against stock. Most affected names had two or three letters.

With the phrase changes in `f154c68`, compare the extra weight for
automatic corrections of Latin names of up to three letters. Keep the
spoken forms unless the row says otherwise. All later recordings start
with no field evidence. The same 464 development clips and 9,633 reference
characters were used in every row.

| Short spelling in a fresh field | Changed texts | Fewer errors | More errors | Errors | Deletions |
|---|---:|---:|---:|---:|---:|
| Stock, no corrections of any length | 0 | 0 | 0 | 1,229 | 322 |
| Personal weight 3 | 48 | 9 | 20 | 1,251 | 297 |
| Nearby weight 1 | 34 | 6 | 8 | 1,226 | 309 |
| No extra weight | 29 | 7 | 6 | 1,221 | 311 |
| No extra weight and force high familiarity | 29 | 7 | 6 | 1,221 | 311 |
| Remove these short corrections | 11 | 4 | 4 | 1,227 | 317 |

We chose zero extra weight without overriding the model's familiarity.
For one speaker errors increased from 205 to 213 compared with weight 3,
back to the stock count. Another fell from 840 to 802. The third stayed
at 206. Keep weight 3 when an entire nearby name or an active topic of
strength at least 1 backs the short spelling. A separate unit test checks
case, prefix collisions, decay, unchanged Chinese words and longer names.
This experiment does not estimate accuracy with a live topic.

#### When the input field is empty

Repeat the split on all 23 ASCEND speakers (10,237 input rows). Only
5,072 enrollment clips and 5,067 later clips remain after dropping repeated
references within each speaker. The totals below sum character edits, so
a speaker with more reference characters contributes more. Report
per-speaker results separately. The baseline is the decoder before
`f154c68`. The next two columns include the phrase and short spelling
changes, then the additional check for unrelated Chinese homophones.
All personal columns include pronunciation templates.

| Group | Later clips | Characters | Stock | Baseline | `4453e0b` | `8a35445` |
|---|---:|---:|---:|---:|---:|---:|
| Development, 3 speakers | 464 | 9,633 | 1,229 | 1,411 | 1,221 | 1,219 |
| Original test, 2 speakers | 468 | 8,944 | 750 | 920 | 789 | 789 |
| Additional 18 speakers | 4,135 | 106,992 | 9,706 | 12,818 | 10,143 | 10,145 |

The change in alignment of repeated words in `c9763bd` left the totals
from `4453e0b` unchanged. The homophone check lets a saved edit for
现成 → 线程 compete on those spellings in a fresh field and protects
县城. It saved two edits in development and cost two on the additional
speakers. At `8a35445` every one of the 20 speakers outside development
still had more errors with memory enabled than with stock recognition.
The following experiments therefore test when to use an edit in a new
context. These same test speakers are now retrospective comparisons.

We explored how a preference should apply to later utterances **without**
prose or a field topic. A first sweep tried 18 variants on development
only. Requiring a prefix score of at least 0.5 for every automatic
correction except a disputed one gave 1,220 errors, with 3 clips better
and none worse than stock. Disabling one-off corrections altogether and
suppressing typed spellings overlapping those corrections gave 1,229
(1 better, 1 worse). These prototypes filtered the first three matches
after selection. This can leave no candidate at all, even when a
fourth name had the right evidence.

A second experiment changed the vocabulary deliberately. Supply *only*
spelling memory from one development speaker to a different development
speaker. Work in file order and use these three paired lists, numbered
from one within each speaker.

| Earlier recordings | Later recordings |
|---|---|
| 0007, all 134 | 0012, 1–134 |
| 0012, 1–435 | 0020, all 301, then 0007, all 134 |
| 0020, all 301 | 0012, 135–435 |

Deduplicate normalized prompts within each pair using the same rule as
above. There are 18,820 scored characters. Some of this material also
appears in the same-speaker check. This is a stress test for unrelated
vocabulary. It cannot predict the cost of a real topic change. Never
transfer a pronunciation template between speakers here. With 12
prototypes, the earlier decoder produced 2,319 errors against 2,248
for stock. Requiring an exact alias except for repeated or disputed
corrections, and removing typed words that overlap the target, gave
2,251. Allowing any sound match to a multiword alias gave 2,290.

The final sweep checked the evidence for each correction
**before** taking the best three. If the
spoken alias is exact, test its own preference. Other aliases cannot
lend it their positive context. The tests still allow repeated or
disputed corrections. The following rows are selected from 12 variants.
Each hypothesis sees its own prefix. For speed, the development sweeps
reuse encoder output only for identical input samples in the same
process. All final comparisons use ordinary unmodified recognition.

| Evidence in a fresh field | Same speaker, errors | Better / worse | Different speaker, errors | Better / worse |
|---|---:|---:|---:|---:|
| Prefix ≥0.5, whole aliases or exact sounds of phrase pairs | 1,222 | 4 / 3 | 2,281 | 10 / 19 |
| Prefix ≥0.5 or exact multiword alias | 1,220 | 4 / 2 | 2,263 | 10 / 15 |
| Prefix ≥0.75 or exact multiword alias | 1,223 | 2 / 1 | 2,252 | 7 / 7 |
| Prefix ≥0.5 alone | 1,223 | 3 / 2 | 2,260 | 8 / 13 |
| Prefix ≥0.75 alone | 1,226 | 1 / 1 | 2,253 | 5 / 6 |
| As row 2, drop typed hints | 1,223 | 4 / 2 | 2,248 | 10 / 10 |
| Exact alias only, including single words | 1,223 | 4 / 3 | 2,251 | 11 / 11 |
| Prefix ≥0.5 or any exact alias | 1,220 | 6 / 4 | 2,264 | 11 / 17 |

We chose row 2 on the same-speaker development task. It tied row 8
on total errors and changed fewer clips for the worse. Raising
the threshold to 0.75 reduced the harm from unrelated vocabulary but
also lost two improvements for the original speakers. Keeping hints
from ordinary typing helped on that primary task. In the deliberately
mismatched test, the chosen setting still cost 15 edits over stock.

A separate check with controlled readings exercises visibility in a
fresh field, restoring a literal spelling and returning to the name.
All 382 checks passed, including literal controls. This
only checks the specified examples.

#### Spelling without an active topic

Freeze the selected rule at `d19da88` and repeat the earlier split for
each speaker. Use ordinary recognition with no encoder sharing here.
Each later clip starts with a new input field. The table compares the
spelling result to stock. The last column compares total character
edits per speaker, counting ties separately.

| Group | Stock errors | With spelling | Clips changed | Better / worse clips | Speakers better / tied / worse |
|---|---:|---:|---:|---:|---:|
| Development | 1,229 | 1,220 | 17 | 4 / 2 | 2 / 1 / 0 |
| Original test | 750 | 766 | 17 | 3 / 7 | 0 / 1 / 1 |
| Additional speakers | 9,706 | 9,948 | 316 | 55 / 135 | 0 / 2 / 16 |

Turning on acoustic templates after spelling changed **zero** of the
5,067 later transcripts. Across the three groups, 317 clips included a
target with an active template. The spelling result missed one of those
targets in 53 clips. Only eight included a corresponding alias and two
also passed the sound threshold. In 98 control clips the alias appeared
without its target in the reference. Seven controls passed the sound
threshold. A single clip can test several pairs. A match still needs a
close competing transcript in the decoder. This comparison gives no
evidence of a net benefit from templates.

For another stress test, enroll on the first 349 rows from ASCEND
speaker 0012 and replay only spelling memory on the first 349 distinct
Mandarin test prompts in [FLEURS](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data/cmn_hans_cn).
One repeated enrollment prompt drops out. Stock scored 1,216 errors in
13,290 characters and both `8a35445` and `d19da88` scored 1,228.
The latter changed four transcripts, three for the worse. This comparison
uses different speakers and domains and overlaps other tests on FLEURS.

#### Which reading did the edit confirm?

For the next round we used the three development speakers and six of
the additional speakers (0001, 0002, 0004, 0005, 0006 and 0008) for
development. Their 1,745 later clips contained 43,987 characters. All
23 speakers had already appeared in the earlier comparison. Keep the
other 14 out of this round of tuning. Keep each enrollment fixed and
compare spelling alone with the same stock recognition.

| Development variant | Character edits | Changed clips | Better / worse |
|---|---:|---:|---:|
| Stock | 4,507 | 0 | 0 / 0 |
| `d19da88` | 4,599 | 164 | 32 / 68 |
| Check each alias separately, allow every complete multiword alias | 4,507 | 73 | 11 / 18 |
| Also check the prefix for ordinary phrases inside sentences | 4,497 | 61 | 10 / 12 |
| Remove the full phrase exception even without a prefix | 4,501 | 52 | 8 / 11 |

The development sweeps reused a result when all the matching decisions
in a recording were identical across variants. A one-off correction
needs a lexical margin of 0.5 and, where
available, a similarity of 0.70 to its original context. See the
[matching rules](design.md#learning) for exceptions. With no active
topic, the new rules also limit spelling hints from typing to exact
matches and test disputed names in both directions. Requiring a prefix
check for every multiword alias inside sentences gave the same totals
as exempting single names and technical phrases. Keep those exceptions
for the [scripted field tests](#when-recognition-starts-with-the-name).
In the selected variant, a few large improvements outweighed a larger
number of regressions.

#### Replaying all 23 speakers with the selected rule

Freeze the decoder at `398db8a`. Repeat the [earlier enrollment and
replay](#corrections-on-earlier-recordings) with the same files in the
same order. Any pair or template has to come from earlier recordings
of the same speaker. Score a clip before consulting its reference.
Neither test group contributed to this round of tuning. Both were
scored in prior work, so this is a regression check on known speakers.
The middle four columns count character edits. The last two compare
the revised spelling result to stock.

| Group | Clips | Characters | Stock | `d19da88` spelling | Revised spelling | Plus templates | Clips changed / better / worse | Speakers better / tied / worse |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Development, nine speakers | 1,745 | 43,987 | 4,507 | 4,599 | 4,497 | 4,497 | 61 / 10 / 12 | 2 / 5 / 2 |
| Original test, two speakers | 468 | 8,944 | 750 | 766 | 759 | 759 | 8 / 1 / 2 | 0 / 1 / 1 |
| Additional test, 12 speakers | 2,854 | 72,638 | 6,428 | 6,569 | 6,477 | 6,477 | 113 / 14 / 29 | 1 / 5 / 6 |

On the 3,322 test clips from 14 speakers, stock made 7,178 errors
in 81,582 characters (8.80%). The previous spelling rule added 157
errors. The revised rule added 58 (8.87% total). Relative to the
previous rule, 11 speakers improved and three tied. Relative to stock,
one improved, six tied and seven got worse. There is still a cost to
using saved words in an empty field.

Omit each test speaker in turn and pool the remaining character
counts. The difference between revised spelling and stock ranges
from +0.036 to +0.080 percentage points of character error rate.
Repeating on the nine development speakers gives −0.054 to +0.015
points. These ranges describe sensitivity to speaker selection.
They carry no statistical confidence level.

Across all 5,067 later clips, 317 had a target with an active
pronunciation template. Spelling alone missed such a target in 69
clips. Of these, 15 included a corresponding alias and two passed the
sound check. Among 142 controls, eight passed it. Adding templates
changed **no final transcripts**. An acoustic match alone is
insufficient to select a different candidate.

In the separate [FLEURS transfer check](#spelling-without-an-active-topic)
the revised spelling rule matched stock on all 349 transcripts, with
1,216 edits in 13,290 characters.

#### Capitalization and short names in a fresh field

Repeat the nine-speaker development check above with the same 1,745
clips and 43,987 characters. Use the saved spelling after replaying
each speaker's earlier edits. Count names separately per person and
add the counts. The [capitalization test](#repeating-a-capitalization-change)
uses a fixed word sequence and checks the requested letter case. The
character error count here ignores case.

| Development build | Names | Character edits | Changed clips | Better / worse than stock |
|---|---:|---:|---:|---:|
| Stock | 0 | 4,507 | 0 | 0 / 0 |
| `398db8a` | 38 | 4,497 | 61 | 10 / 12 |
| Check the prefix of an inactive disputed short name | 38 | 4,497 | 61 | 10 / 12 |
| Also remember capitalization, including neighbouring words | 249 | 4,515 | 218 | 33 / 44 |
| Keep the style change on the word itself, `bb6a3c4` | 38 | 4,501 | 24 | 8 / 9 |

Disabling all short Latin corrections scored 4,494 edits, but one
speaker gained 11 errors while another had 14 fewer. We kept the
[narrower rule](design.md#learning). The selected build preserved the
requested style and changed fewer clips. It made four more character
errors than `398db8a` and six fewer than stock. Removing each speaker
in turn changes the gap to stock from −0.039 to +0.015 percentage
points.

Repeating the full 23-speaker replay and FLEURS transfer check on
`bb6a3c4` gave the following case-insensitive edit counts.

| Group | Clips | Characters | Stock | `398db8a` spelling | `bb6a3c4` spelling | Plus templates | Clips changed / better / worse | Speakers better / tied / worse |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Development, nine speakers | 1,745 | 43,987 | 4,507 | 4,497 | 4,501 | 4,501 | 24 / 8 / 9 | 2 / 6 / 1 |
| Original test, two speakers | 468 | 8,944 | 750 | 759 | 750 | 750 | 1 / 0 / 0 | 0 / 2 / 0 |
| Additional test, 12 speakers | 2,854 | 72,638 | 6,428 | 6,477 | 6,465 | 6,465 | 35 / 6 / 21 | 1 / 6 / 5 |

On the 3,322 test clips from 14 speakers, `bb6a3c4` made 7,215 errors
(8.84%, +37 vs stock), 21 fewer than `398db8a` (+58). Relative to
`398db8a`, four speakers improved, nine tied and one worsened. Relative
to stock, one improved, eight tied and five worsened, with the
leave-one-speaker-out difference ranging from +0.018 to +0.052
percentage points. Across all 5,067 clips, 364 had a target with an
active pronunciation template, spelling alone missed 79, 17 contained
an alias and two passed the sound check (controls: 8 of 151); adding
pronunciation templates changed **no final transcripts**. On the
349-clip FLEURS transfer check (13,290 characters), `bb6a3c4` matched
stock on every transcript (1,216 edits). The longer-series rows in the
[continuous replay](#carrying-mistakes-into-the-next-turn) remain
`398db8a` results.

### Time spent matching personal names

Run the two checks separately. The second uses an installed dictionary,
typing and speech models and one speaker manifest as in the
[pronunciation comparison](#when-one-syllable-changes-pace).
Both use the first 180 entries of 4–21 ASCII letters in file order
from `data/tech.txt`. No desktop hints, private word lists, templates or
user corrections enter the tests.

```sh
cargo test --release --locked --no-default-features -p kotovox-voice \
    speech::vocabulary::lookup_cost -- --exact --ignored --nocapture
cargo test --release --locked --no-default-features -p kotovox-voice \
    speech::vocabulary::recognition_cost -- --exact --ignored --nocapture
```

The first test sets up 12 fresh lists at each size. Each list receives
900 queries, including exact names, fragments, spelling variations and
word pairs. It times index construction and lookup together. The second
treats the words as personal names for one run, warms the recognizer,
then times whole-file decoding on up to 20 clips lasting 2–10 seconds.
It excludes loading files, preparing hints and computing errors. The
changed count compares returned text with the zero-name condition
within one build.

On 29 December, compare the previous phonetic distance calculation (A)
with the precomputed substitution costs in `869bab2` (B). Use the same
tests in both builds. To recreate A, replace only
`crates/kotovox-core/src/sound.rs` with the parent revision. Run in
order A B B A B A A B on the same four physical cores sharing an L3
cache. Other speech checks ran on the other cache. Values below are
medians of four runs per build on the Ryzen machine above. The speech
manifest was ASCEND validation speaker 0012. The 20 clips contained
90.56 seconds of speech and 737 reference characters.

| Names | Matches | A, 10,800 queries (ms) | B (ms) | A, 20 clips (s) | B (s) |
|---:|---:|---:|---:|---:|---:|
| 0 | 0 | 1.65 | 1.69 | 5.469 | 5.427 |
| 8 | 324 | 10.74 | 7.30 | 5.457 | 5.455 |
| 32 | 1,308 | 39.90 | 18.37 | — | — |
| 64 | 2,532 | 85.60 | 32.61 | 5.531 | 5.481 |
| 128 | 5,100 | 182.21 | 59.42 | 5.704 | 5.636 |

Match counts agreed in every run. All speech conditions gave 73 errors.
Adding names left all 20 texts unchanged within each run. At 128 names
the lookup test took about a third as long. Whole-file times overlapped
(5.684–5.881 s and 5.559–5.729 s). This check cannot establish a change
in release-to-screen latency.

#### Spelling hints from earlier typing

Repeat the lookup test after limiting names typed in unrelated fields
to exact spellings. Run
`speech::vocabulary::saved_spelling_lookup_cost` in place of
`speech::vocabulary::lookup_cost` in the first command above. For A,
allow these names into the distance loop and reject nonmatching
spellings afterwards. B skips those comparisons. Compare the
original lookup test as a control, since its names still need the
distance loop. Pin to one physical core and use A B B A B A A B for
each test. Other work ran concurrently.

| Names | Spelling matches | A, ms | B, ms | B faster | Control A, ms | Control B, ms |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 0 | 3.58 | 3.14 | 3/4 | 3.17 | 3.32 |
| 8 | 108 | 11.48 | 3.98 | 4/4 | 12.94 | 12.72 |
| 32 | 396 | 29.86 | 4.88 | 4/4 | 29.42 | 30.01 |
| 64 | 780 | 50.34 | 5.20 | 4/4 | 54.44 | 54.66 |
| 128 | 1,548 | 94.89 | 5.84 | 4/4 | 102.23 | 103.68 |

Times are medians of four runs of 10,800 queries. Match counts agreed
in all runs of both tests. A request currently accepts 64 earlier typed
names. The 128-name row tests the index beyond that limit. This
measures the isolated lookup cost. Most recordings need many fewer
queries and also incur inference and drawing costs.

### Cost on one CPU

Release builds used native CPU instructions, four model threads and verbatim
speech. With empty spelling memory, both builds placed the expected spelling
first on 36/40 cases across 862 keystrokes. Run
`kotovox bench docs/benchmarks.md --keys --words /dev/null`.
Median / P95 times were 1.50 / 3.81 ms before and 1.49 / 3.77 ms after.
Peak resident memory was 132,472 and 132,524 KiB respectively. In a separate
160-case check, pressing Enter after one simulated correction took 0.60 ms
at P95 before and 5.66 ms after. The additional model evaluation runs at
review time. Unchanged lines took 3 and 7 microseconds at P95.

For a whole-file comparison, decode the same 102 clips (1,095 seconds)
with `--file` in old, new, new, old order. Both builds used empty user
directories and identical model files. Total times were 31.02, 30.80,
31.12 and 32.10 seconds. The 101 recordings outside the unit example had
byte-identical text in these runs. This checks unintended changes on a
small collection. The difference in times does not establish a speedup.

### Short pauses before release

The old release check could complete after 200 ms of quiet, while the
decoder still treated the last 350 ms as potentially unfinished. With
300 ms of quiet and 100 ms of sound still in transit, the old helper
recognized only the first 1.3 seconds of a 1.4 second test. Release now
uses the decoder's lookback. The existing capture tail stays at 120 ms.
Test both the arriving sound and an all-zero tail with
`cargo test -p kotovox-voice a_quiet_end_needs_no_waiting` and
`cargo test -p kotovox-voice release_during_a_preview`.

The output can also change with the amount of exact digital silence.
Varying the end from 200 to 800 ms in 40 ms steps changed the letters or
characters on 6 of 17 short development clips. Forcing a uniform 640 ms
end changed the non-punctuation text on 8 of 47 eligible recordings
across both splits. We rejected this change without independent references.

The release timing check used the 37 later clips (2.4 to 52.8 seconds
of key hold time), each played twice through one helper per clip, first
cold and then warm. Time runs from writing `stop` to reading `final`. It
excludes microphone wake-up and application rendering. The helper used
verbatim mode and empty private user directories. Learning and sample
collection were off. The checks ran alongside other local tests. The
old and new release checks ran in separate passes with different clip
order. Three interrupted measurements were repeated from the start of
their respective clip. The timings are descriptive.

| Helper | Replies | Median | P95, nearest rank | Maximum |
|---|---:|---:|---:|---:|
| Reference | 74 | 156.6 ms | 345.3 ms | 514.2 ms |
| With context and the longer lookback | 74 | 179.4 ms | 344.7 ms | 524.8 ms |

Of the 37 cold/warm pairs in the second pass, 30 had identical text,
and 31 agreed after stripping non-alphanumeric characters. One pair had
different alphanumeric lengths. Preview timing, silence and settling in
long recordings can still affect the result. Matching lengths do not
demonstrate that all spoken words were heard. Both versions completed 62/74
replies in under 250 ms. The median increased by 22.8 ms in this run.
These checks used no human reference transcripts.

#### Starting again after a finished answer

In a separate check, launch the verbatim helper with `--play FILE` and
use its line protocol on pipes. Send `transient` and `start`, wait for
the hold time, send `stop` and read through the first `final`. Immediately
time a new `transient`, `start`, `cancel` and the matching empty `final`.
This latter round trip measures whether the command reader was available
for the next press. It includes reopening a local WAV, and excludes device
wake-up and Fcitx. Neither command sequence enables capture or learning.

Use the one-based row numbers of the short development manifest in
[the joined speech check](#short-clips-and-joined-speech). A is `8a35445`.
B releases the command reader as soon as the previous answer is final.
Use four physical cores, with other jobs running elsewhere on this machine.
For each condition repeat twice in one process, then start a fresh process
for the next letter. Values are medians of four trials per build.

| Row | Hold | Order | First stop to final, A → B | Next start and cancel, A → B |
|---|---:|---|---:|---:|
| 87, quiet end | 5.10 s | A B B A | 0.11 → 0.10 ms | 120.44 → 0.50 ms |
| 1, quiet end | 6.30 s | B A A B | 0.10 → 0.14 ms | 120.66 → 0.73 ms |
| 87, release during speech | 2.50 s | A B B A | 241.93 → 243.09 ms | 0.43 → 0.47 ms |

Every first reply was nonempty and identical within its row and hold
time. Release during speech still allowed the full tail to arrive. An
additional source test checks that dropping the acknowledgement without
answering cannot shorten the waiting period.

## Post-commit edit samples

On 29 December 2026 the following checks used release builds, the installed
public models and dictionary, four inference threads and empty personal memory.
The example uses a fresh in-memory vocabulary for each editing scenario.

```sh
export KOTOVOX_DATA="$HOME/.local/share/kotovox"
export RUSTFLAGS="-C target-cpu=native"
cargo run --locked --release -p kotovox-lm --example review_check
cargo run --locked --release -p kotovox-voice --no-default-features --example field_check
```

All 40,602 preferred character readings agreed with a full scan. The lazy
index uses 46,273 eight-byte entries with this dictionary, about 362 KiB.
For 64 edit prefixes, stopping at the required value projection preserved
the context features and the next typing scores compared with a cold full pass.
The existing field check kept 48/48 field prefixes, 48/48 spoken prefixes
and 12/12 topic changes on its controlled acoustic inputs.

Each of seven edits was tried with surrounding text, terminal backspace and
retyping, another dictation before submission, and a change after Enter.
With sampling enabled this gave ten submitted edits, five provisional and
thirteen skipped. The ending `的时候 → 是吗` qualified for replay without
becoming a persistent substitution. Date changes and deleting a filler
were skipped. With sampling disabled there were no annotations. The two
settings produced the same spelling preferences and pronunciation feedback.

Starting with `2ee357a`, [three local replay modes](guide.md#testing-corrections-made-after-dictation)
can compare partial references without passing them to the recognizer.
The stock mode isolates the decoder, the ordinary mode uses current local
spelling hints and the pronunciation mode additionally reads enabled
templates. All use whole-file replay without field history. A saved pair
can be absent from current hints. A loaded pair still needs acoustic and
linguistic evidence. Previously corrected clips can overlap with a
user's memory and cannot measure generalization.

The edit tests include a mixed-case name and a two-word spelling whose
normalized character distance is zero in all three replays. Only one
replay has the corrected casing and word boundaries. One retains the
original and one remains unresolved. Other tests cover adjacent Han,
repeated words, unrelated mentions and a longer identifier with the same
prefix. The reports expose counts only.

For template coverage, store a synthetic edit from `web` to `vibe` next to
`coding`. The test supplies a template for the full phrase. A lookup of
the isolated word gives zero loaded in both sets of counts. Looking up
the phrase gives one loaded for the expanded pair alone. The same
check rejects a different position, punctuation in the middle, two edits
and an identical pronunciation.

The timing loop discards ten warm-up iterations and measures 160 changing
prefixes per setting, alternating order and clearing the model's prefix cache.
It measures Enter in the Rust session through formatting the feedback.
The project name is already in the test vocabulary. Disk writes, application
drawing and release of the microphone key are outside this measurement.

| Enter after correcting a project name, sampling on | P95 run 1 | P95 run 2 | P95 run 3 |
|---|---:|---:|---:|
| Full evaluation of the correction prefix | 6.13 ms | 6.76 ms | 5.63 ms |
| Stop at the required value projection | 3.85 ms | 4.04 ms | 4.12 ms |

The two versions above used the same review logic, run in alternating order.
In a separate busy session P95 reached 11.20 ms with the full pass and
7.35 ms with early stopping. These measurements are sensitive to CPU load.
On the three shorter runs the sampled sentence ending took 10–17 µs at P95.

The 862-key benchmark at the top of this file kept 36/40 first choices
in all six alternating runs. P95 for the installed `bda2c38` baseline was
4.62, 4.39 and 4.57 ms. With the index and early stop it was 4.51, 4.45 and
4.52 ms. The small difference gives no evidence of faster ordinary typing.

For a private smoke test, enable both capture switches in an isolated Fcitx
session. Dictate one line, replace a misheard word and press Return. Verify
one additional submitted annotation with `kotovox-voice --edits status`.
Repeat after changing input fields or revoking consent, expecting no increase.
On a new clip, correct a word, start a second dictation, cancel it and restore
the original word before pressing Enter. Its provisional annotation should
disappear if the field still exposes the same line.

`kotovox-voice --edits bench` replays submitted clips on explicit request.
Each reference starts with the archived text and applies only the matched
substitutions. The command reports how many new decodes were closer, equally
distant or farther from these partial references than the original submission.
An additional count compares case-sensitive sequences of alphanumeric runs.
Current word memory can contain the edits being evaluated. The original field,
live acoustic profiles and preview timing are absent. Use this to find regressions,
and use independently labeled clips to estimate accuracy on new speech.

## Losing focus during dictation

The [offline install test](../CONTRIBUTING.md) runs an actual Fcitx
instance without a display. The mock helper accepts only a blank prefix,
`transient` and `start`. While the key is down, the client must see the
draft and the string for committing it must be empty. On focus loss,
the test also checks what Fcitx actually sent to the application.

For a separate end-to-end check, use two GTK 3 entries on an isolated
Xvfb display with a private session bus, Fcitx and home directory. Hide
host devices, audio servers and the network. Feed the public
[ASCEND](https://huggingface.co/datasets/CAiRE/ASCEND/tree/737e9800ae31be9932ba8464c80366559bd28424)
development recording `00036` to an ALSA file input backed by a FIFO
with a null slave. Use the device format reported by CPAL. Here it was
48 kHz stereo float32. Divide each mono signed 16-bit sample by 32,768
and repeat it on both channels for three successive frames. Feed 3,840
bytes every 10 ms with 140 ms of leading zeros. Pad the last block and
keep supplying zeros until release. Hold for 2.9 seconds. The ordinary
capture path is important here. Playback always disables sampling.

1. Enable the three local opt-ins in the disposable profile. Seed a
   personal `nihao` spelling and an unmistakable word substitution.
2. Move focus between the two windows while the preview is visible.
   Repeat just after release, while the final result is pending. Verify
   actual loss of focus in the source and focus in the destination.
   Both entries and the sample archive must stay empty.
3. In a field reporting its capabilities, also switch to password mode
   while composing, while holding the key and just after release. Test
   Escape during dictation. Check again for stray commits and files.
4. Finish a recording in each of three successive entries, using the
   GTK Fcitx module, XIM and the GTK Fcitx module again. Confirm that
   only the first and last use either personal spelling.

Before the flag fix the original entry could receive a partial sentence
on focus loss. With the fix, both focus checks passed over GTK and XIM.
Two complete three-window runs left one, one and two samples respectively.
The entire state directory matched byte for byte across each XIM step.
Repeating the sequence with `--play` reproduced the spelling differences
and left the sample archive empty. An application can still mishandle
preedit or fail to tell the input method that focus has moved.

Check the fixture itself. In an earlier setup an ALSA plug converted
mono 16 kHz input, but 2.9 seconds of feeding often gave only 1.95 seconds
of captured audio. Even decoding one of those saved WAV files directly
missed the expected first character. Discard that setup. With the device
format above and `67f11d1`, all 12 independent captures retained the
35,199 source samples exactly, beginning at sample offset 2,240, with
only silence outside. All 12 kept the expected initial character. This
exercise checks the path through CPAL without using a physical device.

### Private fields on Wayland

Repeat the check with GTK 4.24.2 on a nested niri display using a
private session bus and software rendering. Hide the host display,
microphone, audio servers and network. Use the `398db8a` plugin
and verbatim helper, with `--play` on the same public recording.
Create a new process and GtkEntry per case. Connect to
`preedit-changed` on its GtkText delegate. Check that the draft is
nonempty before interrupting it. Check the application buffers for
stray commits, including commits in the unfocused window.

| Input path | Password transitions | Move to another window | Escape | Ordinary typing and dictation |
|---|---:|---:|---:|---:|
| GTK Wayland input context | 3/3 | 2/2 | 1/1 | 4/4 |
| Fcitx GTK module with `GDK_SCALE=2` on Wayland | 3/3 | 2/2 | 1/1 | 4/4 |

1. Type `nihao` without selecting a candidate. Turn off entry visibility
   and set the input purpose to password. Check that the draft clears.
   Another letter must pass through directly.
2. Hold right Alt for at least 1.98 s. Test the password transition
   during dictation and about 12 ms after releasing the key. Repeat both
   times with a second window taking focus instead. Confirm activation
   of the destination and deactivation of the source. Separately cancel
   a visible draft with Escape before releasing the key.
3. For the ordinary controls, select 你好 with Space twice and check
   that both dictations begin with the expected first character. Finally
   make the same entry a password field and type five literal letters.

These checks use synthetic input events and real toolkit widgets.
They do not cover applications with custom text handling or establish
that every toolkit reports password flags. Playback skips sampling.

### Checking an edit after dictation

Use the same isolated GTK 4 setup with a deterministic helper, a local
synthetic clipboard and a new state directory for each case. Enable
pronunciation learning and both sample switches only in this directory.
Have the first request return `我们在用 code box。`. Replace the two
English words with `Kotovox` and press Return to submit. Count the exact
submitted edit, acoustic feedback for that turn and the presence of the
spelling pair in the next request. The helper counts messages without
enrolling a voice or writing a recording. This tests the handoff to
learning, independent of recognition accuracy.

| Edit | Wayland input context | Fcitx GTK module |
|---|---|---|
| Backspace eight characters, type the name, finish any composition, submit | All three | All three |
| Switch to a keyboard layout before editing and submit there | All three | All three |
| Select with Shift+Left, paste with Ctrl+V, submit | None | All three |
| Clear the field or mark it private before submitting | None | None |

With the Wayland context on this setup, waiting an extra 1.3 seconds
after the paste did not change the result. Pressing End or Left then
Right before submitting delivered all three. On the isolated display
the surrounding-text events still contained the old word until the
cursor moved. See the [GTK input context](https://github.com/GNOME/gtk/blob/4.24.2/gtk/gtkimcontextwayland.c#L1198-L1224)
and the [Wayland text input protocol](https://wayland.app/protocols/text-input-unstable-v3).
This observation depends on the client and compositor. No clipboard
access or extra cursor movement is built into Kotovox.

To test a stale report, seed only the synthetic pair at the minimum
confidence for a hint. On `398db8a` both submitting the original words
unchanged and submitting after a paste with stale surrounding text
dropped the hint from the next request. Reproduce the difference at
the Rust interface with `installed_model_needs_a_visible_edit_after_paste`.

Repeat on `3f91a1d` with the same GTK Wayland entry. After a paste
without a new snapshot the existing hint survived. No correction or
acoustic feedback was reported. Submitting the original text without
an edit still lowered its weight below the threshold. Typing the
replacement or moving the cursor after the paste produced all three
signals. A previously unknown spelling still needs a visible edit.

Also repeat the unseeded check with both input contexts on `3f91a1d`.
In each of the 12 cases per context count two committed turns, or
three when continuing before Return. The table above held. Switching
back before submitting also passed. When continuing immediately after a
paste, the Fcitx module sent a provisional edit before the second turn.
The Wayland path first reported the new spelling after that turn. Both
learned the spelling and sent acoustic feedback by the third request.
Neither attributed a submitted sample edit to the first recording when
the second insertion split its text before the final punctuation.

#### Accepting a corrected spelling across ten turns

Use the same two input contexts and a deterministic helper with
empty memory. Start with `我们在用 livemap。` on turns one and five,
replace the name with `LiveMap` and move Left then Right. Let the helper
start with `LiveMap` on turns two through four and six through nine.
Leave that spelling alone on the first six of those turns and change
it to `LIVEMAP` on turn nine. Submit with Return and have the client
clear its entry before each new request. Turn ten only probes the result.

| Hints reaching the helper, per input context | `3f91a1d` | New build |
|---|---:|---:|
| Requested spelling on turns two through nine | 2/8 | 8/8 |
| Reinforced after the second edit on turns six through nine | 0/4 | 4/4 |
| Latest capitalization on the last turn | 0/1 | 1/1 |
| Pronunciation examples sent | 0 | 0 |

A submitted [sample replacement](#post-commit-edit-samples) has stricter
requirements. The module sent three sample edit messages. The Wayland
context sent one. In a separate pass on Wayland, count empty surrounding
text reports between clearing the entry and pressing the dictation key.
There were none in ten turns after programmatic clears. Pressing Left
then Right in the empty entry gave ten, and clearing with Ctrl+A and
Backspace between turns gave nine. Both controls delivered all three
submitted edits. An uncertain field boundary can prevent a sample match
even when a spelling can be learned. No recording or sample file was
written by this test.

## Embedded XIM candidates

This is a synthetic GTK 3 view on a private X server. The view draws the test
field and reports its caret to a GTK input context. The candidate list in each
screenshot is the Fcitx classic UI running Kotovox.

| Original position | With the scale check |
| --- | --- |
| ![Candidate list far to the left of the field](images/xim-before.png) | ![Candidate list aligned with the caret](images/xim-after.png) |

To reproduce, give Xvfb a monitor wide enough for the view **and** the popup.
Set the XSettings window scale to two. In a GTK 3 runtime using XIM, embed
a 600 × 260 logical window in a same-size X11 parent at physical (128, 96).
Set the input context's client window to the embedded window, and the caret
rectangle to (409, 167, 1, 16) in widget units. Leave the pointer inside the
field, activate Kotovox and type `ni` without committing. Query the mapped
candidate window relative to the X root. The screenshots crop to the view.

The reference build at `e1590da` put the left edge at 537 px. With the check
it was 946 px, matching 128 + 2 × 409. At scales one and three the observed
positions were 473 and 1419 px. On a 1280 px monitor a 151 px panel stopped
at 1129 px as expected. A separate wide field at scale two reproduced a
horizontal-only error. The y coordinate stayed fixed for three pointer
positions across the row. With the pointer away the original position won.

The 16-case check also covered a non-embedded view, a standard GTK entry, a
direct Fcitx client, an already scaled point, ambiguous positions, moving the
pointer during composition and restarting composition after canceling.

### First candidate latency

On a local Xvfb display with GTK 3.24.24, alternate the two native CPU release
builds, reversing order between pairs. Time an XTest press of `n` to the X11
map notification after dismissing the previous list with Escape. Discard eight
warmups and measure 80 openings per run. This includes window handling and
scheduling, and stops before the compositor presents a frame.

| P95 in ms | Pair 1 | Pair 2 | Pair 3 | Pair 4 |
| --- | ---: | ---: | ---: | ---: |
| Reference | 1.343 | 1.332 | 1.379 | 1.410 |
| Scale check | 1.362 | 1.422 | 1.416 | 1.359 |

Temporary timing around the placement check alone gave P95 of 70–91 µs in
four further 80-opening runs. An earlier loaded pair reached 12.317 ms for
the reference and 10.712 ms for the development build. The main timing table
describes this local test environment and cannot guarantee desktop latency.
