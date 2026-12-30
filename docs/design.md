# Design

## Goal

Say or type a sentence such as "把 niri 的 config 改一下" without thinking about the input method.
Developers mix languages in every sentence, and the names they use are in no dictionary.
The goal is to speak as naturally as in conversation and have an occasional correction
help the next time the same subject comes up.

## Parts

```text
 keys ──▶ fcitx5 ──▶ addon.cpp ──▶ Session ──▶ Converter ──▶ spelling graph
          (C++, Fcitx events)      (Rust)                      + dictionary
                                   │  ▲                       + Latin words
                       context and │  │ text                  + remembered choices
                             names ▼  │                       ▼
 right Alt ──▶ kotovox-voice (own process)                 beam search ◀──▶ LanguageModel
              microphone ▶ Recording ▶ Listener                                 ▲
                                       ├─ speech model: what does it sound like │
                                       ├─ names: what is likely to come up      │
                                       └─ language model: what makes sense ─────┘ (same file)
```

Typing runs inside fcitx5: one process fewer, no messages to wait for, and the model file is
memory-mapped, so the system can drop it when memory is short. Speech runs outside, because it
needs several hundred megabytes during recognition, and a problem there must never stop typing.

Voice recognition uses X-ASR and the same Evil-1 file as typing, running in
verbatim mode to preserve spoken revisions.
The [stock benchmark](benchmarks.md#speech) uses verbatim recognition with
fixed dictionary terms and no local names.

## Typing

**1. Spelling graph** (`scheme.rs`). A table maps key strings to syllables with a cost: full
syllables, initials (`zg`), swapped letters, optional regional confusions. When a full spelling
fails, prefix and suffix reachability constrain extra repairs to places where one change
can complete the spelling. These include repeated keys, horizontal neighbours and swaps
inside or across syllables. Explicit separators disable the extra pass. Every edge is priced by
how much it costs beyond the cheapest reading of the whole input, and expensive detours are cut.

A second `a`, `e` or `o` at the end of a syllable can stand on its own.
Keep the literal spelling. When there are full syllables on both sides,
allow an extra key only if both original edges survived pruning. Protect
longer syllables like `an` and words like 邪恶. The alternative has a
[larger ranking penalty](benchmarks.md#repeated-final-vowels) so that
shortening a perfectly valid phrase takes strong evidence.

**2. Lattice** (`lattice.rs`). Dictionary words, remembered choices and Latin words are laid over
that graph. Latin words come from four places, from the most to the least expected: near the
cursor, personal, technical, ordinary English. If a stretch of letters can be neither Pinyin nor a
known word, it may be a new one, such as `xremap`.

**3. Search** (`search.rs`). Neural Pinyin decoders usually advance one *character* at a time. That
is unfair to mixed text: after three steps one path has read `这个函`, another only `fun`. We
advance by *position in the input*. All paths at one position have used the same keys, so an
English word and Chinese characters compete on equal terms. The letters of an English word are
known in advance, so they are scored in the same model run as everything else at that position.

**4. Score.** The model and the dictionary each estimate every word, and the two are mixed in log
space (`combine`). The model knows context. The dictionary knows rare words. A dictionary word
replaces the separate scores of its characters.

The first page keeps the two usual whole-input readings by default. For a
fully covered input with at least three segments, the last search step can
return up to two further readings from the same shortlist. They have to be
within five log units of the best result. This uses no extra model steps.
On a full second page, an extra reading can displace a partial choice only
when a shorter prefix with the same text and key boundaries up to that
point remains visible. Otherwise the extra reading waits until page three.
This keeps the first-page numbers stable and protects distinct starts.

**5. Memory** (`memory.rs`). Alternative selections are held until commit. Explicit names from
`words.txt` survive deletion of a learned spelling. Remembered mappings are capped at 4,096
entries and saved by replacing a private file. Sensitive fields bypass the decoder.

The panel may hold on to a candidate after the composition has changed.
Each candidate belongs to one list. Selection checks focus and list identity
before using the index. When a field becomes sensitive,
[Fcitx can deactivate the input method](https://github.com/fcitx/fcitx5/blob/5.1.25/src/lib/fcitx/instance.cpp#L704-L722)
while the old flags still apply. A capability change cancels composition.
Switching keyboards explicitly can still submit unfinished text.

### XIM candidate placement

GTK 3's [XIM adapter](https://github.com/GNOME/gtk/blob/3.24.24/modules/input/gtkimcontextxim.c)
can send a spot in logical units. The [Fcitx XIM frontend](https://github.com/fcitx/fcitx5/blob/5.1.25/src/frontend/xim/xim.cpp)
translates it from the client window to the X root. An embedded view can report
half the expected offset at scale two. Ordinary entries often have a separate
child window positioned at the text itself, so scaling root coordinates would
move already correct candidates.

On the first candidate list of a composition, the adapter checks for a local
XIM point in a focused child filling its parent. It reads the screen's
[XSettings](https://specifications.freedesktop.org/xsettings/latest/) integer
window scale. If the scale exceeds one it checks the pointer once, in the same
window. The Rust check works in window coordinates. The scaled x must move at
least one line, be at least twice as close to the pointer and be within a quarter
of the window width. The original y wins if it is on the pointer's line.
Otherwise the scaled y must match the line. A line allows 32 logical pixels.
Out-of-bounds, missing or contradictory evidence leaves placement alone.

The client can repeat the same spot on key release. While the list is visible,
the plugin reuses the correction for that spot only. Movement to another spot
invalidates it. Closing the list releases the correction. Native Wayland,
direct Fcitx clients and non-embedded windows keep their normal placement.
See [the visual regression check](benchmarks.md#embedded-xim-candidates).

## Editing an unfinished sentence

An initial can match hundreds of characters. Looking up the same words again for every key
makes long compositions expensive. The converter keeps one checkpoint from the last search.
It includes the readings examined by the dictionary walk and the unfinished words that cross
the checkpoint. The next edit can reuse those rows only if the dictionary, readings and
spelling costs still match. A learned mapping in the prefix forces a fresh lookup.

For ranking, the decoder finds the last matching position that no syllable or Latin word
skips over. It replays the surviving paths up to that point using fresh model handles.
This requires matching Latin choices, beam width, letter budget constraints and a model
that explicitly allows score reuse for this context. The final choice is always rescored.
Clearing the context discards the checkpoint and the model states together.

## The language model

`kotovox-lm` runs character-level Llama models in GGUF with eight-bit weights.

- Prefixes form a tree. A new key adds a few nodes and reuses the rest.
- Typing caches up to 1,024 states. A full cache recycles unused leaves from the
  oldest search first. Every path starts at the root, so a parent is at least as recent
  as its children. Breaking ties by depth keeps live paths intact. Inference runs in
  append order even when the new rows occupy scattered slots.
- A dense speech preview can outgrow the 895 places left after reserving
  the context and start token. Before rolling the context, ask the reader
  to extend the current search once to 1,919 places. Evil-1 allocates rows
  on demand. Its extra attention keys and values take at most 16 MiB.
  Larger attention rows disable the extension. A further overflow still
  starts a new search, and the next recording begins with an empty cache.
- One row of weights is multiplied with up to four inputs at once, so memory is read once.
- AVX-512 VNNI, AVX2 and portable kernels give the same result. Tests compare them.
- Each matrix job divides its output into disjoint row ranges. Helpers try
  their usual range first. After finishing its own range, any thread can
  claim work that has yet to start, including the thread handling the key.
  The caller waits for every claimed range to finish before reusing the
  output buffers. No search candidates are dropped to meet a time budget.
- A finished prefix keeps its quantized hidden vector. For repeated lookups, it can also
  cache one list of up to 256 token IDs and their scores. The order of tokens must match.

## Voice

Hold right `Alt`, speak, release. A command reader closes the input independently of recognition,
allowing up to 120 ms for trailing sound on release. Cancel skips this delay. A new recording
supersedes an outstanding result. Each cancelled recording still consumes exactly one terminal reply.

A voice preview carries `TextFormatFlag::DontCommit`. Focus loss can
submit the client's preedit before the engine sees the reset, either
in [Fcitx](https://github.com/fcitx/fcitx5/blob/5.1.25/src/lib/fcitx/instance.cpp#L1130-L1146)
or in a client such as [GTK 3](https://github.com/fcitx/fcitx5-gtk/blob/master/gtk3/fcitximcontext.cpp#L690-L701).
[Fcitx skips flagged spans](https://github.com/fcitx/fcitx5/blob/5.1.25/src/lib/fcitx/text.cpp#L104-L113)
when building the string to commit. Only a final reply for the focused
field can submit dictation. Normal typing keeps its own preedit behavior.

The recording panel starts with a hollow circle. The timer starts at the first
two consecutive 10 ms blocks above about −82 dBFS. This rejects startup zeroes
and isolated clicks. It detects signal, including background noise. It cannot
prove that speech is intelligible. The meter checks startup at 100 ms intervals
for up to two seconds, then follows previews. After two seconds without buffers
the panel warns No audio. Continuing buffers without signal produce Silence.
Meter messages never trim audio or reach the application's text field.
With test capture enabled, `timing.json` records the time to the first buffer
and stop command, full audio duration, `first_signal_offset_ms` on that audio
timeline, and `stop_to_result_ms` in the helper. This excludes helper startup,
key delivery and application display.

`--samples timing` summarizes these fields independently. It compares
received audio with elapsed capture time only when `start_to_stop_ms` is
at least 2,000. A final buffer can legitimately push the ratio over 100%.
The report can flag a short capture even if the record has no latency
measurement. Duration alone says nothing about the contents of a buffer.

For a sampled recording the plugin starts a monotonic clock when handling
the key release. Upon return from `commitString` it sends `submit-ms` on a
separate line immediately before the existing `committed` acknowledgement.
A helper with a pending clip records this as `release_to_commit_ms`. A missing,
out-of-order or malformed duration leaves the old acknowledgement intact.
An unacknowledged duration cannot save a recording. Only a cooperating
client can measure its own rendering.

The addon advertises `can-commit` per request and sends `committed` only after calling
`commitString` for a focused, non-sensitive field. This acknowledges submission, not
application acceptance or later editing. Only an explicitly enabled microphone request
can retain a pending clip. The next request replaces it. Legacy clients, playback,
cancelled results and disconnects cannot publish it. The helper checks the opt-in
again under a directory lock, counts logical bytes including incomplete writes and
publishes each clip by renaming a private directory. No extra model runs during capture.

Only newly captured samples are resampled, at common boundaries of the device and model rates.
Previews run at least 400 ms apart and slow down when recognition takes longer.
For a preview that cannot be reused, the helper checks for release before and after the
encoder pass and between decoder frames. Interrupting an unfinished preview
leaves the recording position and audio intact for the final pass. An encoder
call already in progress must still finish.
The helper checks for an unfinished word at release. A completed preview with
terminal punctuation, 350 ms of quiet and at least 40 ms of digital silence
can be reused while all additional samples are zero. When the noise gate
has closed more recently, recognition can start while the capture thread
waits for the 120 ms tail. The provisional result stays private until the tail
arrives. Any nonzero sample invalidates this shortcut. If a preview was
interrupted and the last word is unfinished, the helper waits for that audio
before starting again. Release uses the decoder's existing 350 ms late-word
window to decide whether a pause is long enough. This looks back at samples
already in memory.

If the decoder finishes on release, the command reader used to wait for
the rest of the 120 ms even though that audio could no longer change the
answer. This delayed a rapid second press. The reader now gives each release
its own reply channel. Only an explicit final answer lets it drop the source
early. A provisional answer, a dropped reply or an unfinished word keeps
the full tail. A late answer cannot shorten the next recording.

The helper exits after five idle minutes. Capture starts immediately. A cold helper
checks the buffered audio every 100 ms until it hears enough sound to load the models.
After a recording on Linux with glibc, wait five seconds without a command
before asking the allocator to return unused pages. A queued command postpones
the request. The same event receiver then waits out the remaining idle time.
No extra thread or periodic timer is needed. Loaded models and active feedback
are still available. The plugin never trims the allocator in the Fcitx process.

The installer preserves unchanged files and replaces changed files by rename. Before
each recording, the frontend checks the helper's file identity. A replacement can
take over between recordings without interrupting the current utterance. The loaded
plugin itself stays in Fcitx until the next session. On Linux, `kotovox status` uses
the session bus and `/proc` to check these two components separately.

### Spoken corrections

Every voice installation uses the same local path. The X-ASR Zipformer
transducer, Evil-1 reader and learned vocabulary produce the transcript.
Verbatim decoding keeps recognized fillers and skips hesitation or restart
deletions. The helper considers up to four short English word pairs in the
cursor prefix as temporary recognition hints. Explicit vocabulary mappings
take precedence over these hints. Install updates by rename to leave active
mappings valid.

### Hearing and understanding at the same time

A speech model writes down what it hears, and that is often not what was meant. People hesitate,
start over and use names the model has never seen, and most mistakes in Chinese are another
character with the same sound. Repairing the finished text is hard, because by then nobody knows
what else the sound could have been. The speech model's beam search in `decode.rs`
makes the first choice. Each guess explains the sound so far and is judged twice.

- *Heard*: how well its pieces fit the sound. A part of the speech model's own reading habits is
  taken away, because a better reader follows.
- *Meant*: how well its text reads after what is already on the screen, according to the typing
  model, minus a price for every difference between what was heard and what was meant.

| What people do | What the search tries as well | It costs |
|---|---|---|
| "um", "uh", 呃, 嗯 | leave it out, together with its comma | nothing |
| 额 that could be a hesitation | leave it out | `hesitation` |
| "我想，我想把" | say it once | `restarted`, or `repeated` without a pause |
| a pause in the middle of a sentence | no comma | `pause` |
| "code box" for Kotovox | every expected name that sounds similar | `misheard`, by difference |
| 现成 for 线程 | nothing extra: the speech model offers both, and the sentence decides | |

Nothing is replaced because a rule says so. It has to read better, by enough to pay the price.
"看看" and "研究研究" therefore stay as they are.

Four details matter more than all weights together, see [the measurements](benchmarks.md#speech):

- **The beginning.** Before the first word, the model expects no last piece at all, and not a
  blank. It misses first words otherwise.
- **Unclear speech.** At every single moment it can seem likely that nothing is said, and still be
  certain that something was said by now. `Alone` adds the evidence up over a few steps, and every
  guess has to explain most of the words that were certainly there. Otherwise whole sentences vanish.
- **Noise.** It leaves a little doubt at every moment, and never ends. So evidence is also forgotten
  within a few steps. A recording in which nothing was ever certain stays empty. A sustained sound
  can still generate dozens of identical syllables. The decoder checks for a
  [weak loop](benchmarks.md#sustained-noises) only when the entire result repeats one letter or
  character. Both the strength and number of independent acoustic emissions matter.
- **Faint speech.** A recording that is so quiet that details would get lost is made louder first, all
  of it by the same amount and only as much as it needs.

### Names

Names are compared by sound. `kotovox-core/src/sound.rs` turns Pinyin and English spelling into one
small alphabet, so "koto vox", "cotovox" and 科托 can be compared. A name may differ from what was
heard in less than a quarter of its sounds. That is already the difference between "Noctalia" and
"actually".

| Source, most expected first | Lifetime |
|---|---|
| `words.txt` | until edited |
| words that were corrected, and what they were heard as | learned, fades when it turns out wrong |
| names that were typed | learned |
| up to eight names in the line before the cursor | one recording |
| up to twelve weighted terms in the same field | at most eight turns |
| Chinese words that were chosen by hand while typing | learned, breaks ties only |
| installed applications, projects with a Git repository, running programs (`system.rs`) | looked up, never stored |
| the technical list | built in |

The typing model says how well known each name is in general. Well-known words such as "code" are
heard well without help, so they only get their spelling from the list. Names the models have never
seen are the ones that need help, and no language model can judge them, so they have a fixed price.

A nearby full name or a topic weight of at least eight eighths makes
a spelling active. Two consecutive mentions or a recent edit can supply
that evidence. A prefix of a longer name does not count. A name typed
elsewhere can still supply casing and spacing. Until it becomes active,
it has no extra weight or approximate sound matches. Leave it out of
the phonetic distance loop if it has no aliases after merging. Explicit
entries in `words.txt` keep their original priority.

An automatically corrected Latin name of at most three letters also
starts with zero extra weight outside its topic. Repetition alone
does not promote initials. For any one-off correction in a new field,
require the spelling itself or an exact confirmed alias. Look up the
preference for **that alias** when available. Require a lexical margin
of at least 0.5. If the model has a direction for the intended spelling
and a current prefix vector, also require cosine similarity of at least
0.70. An older profile can still use the lexical check. Prefixes in one
recording share acoustic comparisons, never the decision. Keep enough
fallbacks to fill three places after excluding unsupported candidates.

If the user has confirmed both spellings, a short Latin name still
needs that prefix evidence to enter the beam as a personal suggestion
in an unrelated field. Matching the name's own letters can affect the
search even with zero extra weight. The ordinary speech path can still
produce those letters. Matching the alternative the user corrected
runs the [two-way comparison](#learning) instead. A matching topic
or nearby name keeps the usual local preference.

A reading with at least 16 points can stand alone outside its topic,
except for short Latin names. A single confirmed reading of a longer
Latin name can then tolerate small changes of sound. Separate aliases
cannot borrow each other's confirmations. The frontend sends the
reading index with the optional `reinforced` message when there is
more than one. Treat a legacy unindexed message as evidence only
when there is exactly one reading. No new memory file is needed.

Two cases have other evidence. The user may have taught both readings
to the classifier. A complete multiword alias can also identify a
Latin spelling longer than three letters. Accept that evidence alone
for a single name, a phrase whose words all occur in the weighted
technical dictionary, or a recording with no usable prefix. For
example, `code box` can propose a name and `web coding` can propose
`vibe coding`. Two ordinary phrases competing inside a sentence still
need support from that sentence. A remembered Chinese homophone must
match the intended spelling or a confirmed alternative. This keeps
现成 → 线程 from taking over 县城. Short Chinese names with different
pronunciations have a separate check on the words that follow.

For a Latin phrase with a correction, common words can hide a different
ending inside the usual distance allowance. Merge the available aliases
first. Keep the phrase and its confirmed aliases in the exact phonetic
index, and leave them out of the approximate index. Spacing and case can
still vary. Single names and phrases without a correction keep the usual
matching rules. See the [replay across recordings](benchmarks.md#corrections-on-earlier-recordings).

### Short Chinese names

An uncommon two-character name can leave the beam before its next word is
audible. The dictionary may also list only a longer name. `Lexicon::short_names`
finds possible endings of four-character entries whose Pinyin initial and
second syllable match a weighted Latin spelling. Several unrelated endings
can match one spelling. The match only supplies candidates.

The same lookup lets the frontend recognize an edit to either character of
a short name and count distinct mentions in the current field. After Enter,
if the cursor context is empty, the helper can give Evil-1 one matching field
topic as an initial context. A saved correction alone cannot supply this topic.

Before settling each preview, `terms.rs` compares two spellings using Evil-1.
One character stays fixed and at most one phone in the other may change.
The check compares both the whole phrase and up to three following characters
in one batch. A conflicting left boundary or a neighboring numeral can block
the change. A Latin label adjacent to a separately attested Chinese name
can also identify it. For an unknown three-character continuation the first
character may have followed the wrong spelling. Only a unique dictionary
homophone can compete, with separate checks for both gains. Equal byte widths
preserve the decoder's timestamps. The cache holds at most 32 comparisons per
recording. This step cannot insert, delete or reorder text.

### Learning

Nobody has to keep a list. `Session` remembers the last dictations of a line. When the line is sent
or another recording starts, `revision.rs` compares them with what became of them. In an application
that does not report its text, such as a terminal, `line.rs` follows the editing keys instead, until
one comes whose effect nobody can know.

For clients that report both sides of the cursor, review uses the current line even if
the cursor is inside the new spelling. Only text on the left can be preceding context.
Switching layouts in the same field checks completed edits and suspends position tracking.
An unhandled Return in that field can finish the edit before the user switches back.
Losing focus or entering a sensitive field discards the pending review.

An unhandled editing shortcut can leave the old surrounding text in place.
A visible change is still evidence. An unchanged span lowers the weight of a
previous correction only if the input method followed the edits since that
dictation. Starting a later turn can restore tracking for the new text alone.
Without a snapshot, the older turn is excluded from review altogether.

Most edits have nothing to do with hearing. So a change only counts if both parts sound alike. When
both are among the most common words, like 他的 and 她的, the change says something about one
sentence and nothing about the next. What remains is stored as a pair: what was heard, and what was
meant. A close pair counts at once, a distant one after the second time. Each time the
misheard word is sent unchanged, the pair loses weight, unless the user has explicitly
confirmed both spellings.

With a case-only change, both sides share the same lowercase key.
Keep a one-word style change separate from neighbouring words.
Repeating the edit reinforces the requested capitalization. A later
change in style replaces it. Keep the case of unchanged spans in
memory during the check so that a successful prediction cannot count
against itself. Discard an older contradictory preference on load
only when the strings differ at most in ASCII case. Preserve the spelling
and count. A change in case alone supplies neither a pronunciation
example nor evidence for a new sound in another field.

One common character can still carry evidence when the **entire**
dictation and submitted line each consist of a single two-character
Chinese word. Allow one final sentence mark. Require exactly one changed
character, both changed characters common, a dictionary word below the
common-word threshold becoming one at or above it, and a positive sound
distance of at most 0.35 for that character. Exclude numerals. This path
requires one unmodified turn under review, a submission and no ordinary
learned change.

Keep only the latest such pair in that field's turn history and send it
with the optional `whole` hint. The helper checks it against its own
dictionary. Compare once after release, including when the preview came
from the cache. Require the old word to match the entire final result,
ignoring a single trailing sentence mark and preserving that mark.
Explicit vocabulary takes precedence. This path cannot modify a preview,
supply a beam candidate or train a sound template. Accepting the original
word alone removes the preference. Expiry or a field change clears it too.

For a one-word edit inside two Latin words, only a space may join the
unchanged neighbour. A comma, vertical bar or other separator breaks the
pair. If the changed part's sound distance exceeds 0.25 but is below
0.30, check the whole pair once more when both target words appear in
the built-in technical dictionary. The replacement must account for the
entire changed span on both sides. A distance of at most 0.25 over that
pair gives the full phrase the same confidence as a close correction.
Neither a personal entry nor text nearby can supply this evidence.

One changed character can belong to two different words. When both splits give
a two-character dictionary word, prefer the split that leaves a common adjacent
two-character word intact in both versions. For example, changing 公司基房 to
公司机房 teaches 基房 → 机房 even when 司机 occurs more often than 机房. A
punctuation break prevents the neighbouring characters from counting as a word.

In the decoder, a pair gives the search one more possible pronunciation.
The local score in `context.rs` uses up to 16 characters before the edited word.
Evil-1 input embeddings are folded into 128 dimensions, normalized and pooled
with a recency discount. The signs of adjacent embedding coordinates also
contribute in pairs. Different rotations distinguish the order of the characters
and the distance to the proposed name. This lets two contexts share the same last
character without looking identical. The sum is normalized to a unit vector.
An online margin update moves the lexical score toward +1 on a correction and
toward −1 on an explicit reverse edit.

On a confirmed edit, the converter evaluates the short prefix with Evil-1
and invalidates its typing search cache. It takes the 128 attention value
coordinates from the fourth layer from the end. Evaluation stops at this
projection. Repeating the same edit prefix can use those values again.
The incomplete rows stay pending, so the next typing search discards them
before computing scores. A fully evaluated typing prefix needs no extra
forward pass when it already matches. Normalize each row, weight the
nearest row by 1 and each preceding row by 0.65 times the previous weight, then
normalize the sum. Pooling stops at a sentence break. Each spelling gets its own
quantized running direction. The old direction has weight at most seven and
the new example has weight one. Repeating only one use cannot increase its
vote over the other. Both base models keep their original weights.

An explicit correction can reverse a previously learned use. If the old
directions predicted the other spelling and averaging the new observation
still fails to settle the choice, update the opposing direction once.
Keep its component perpendicular to the edited cue pointing the same way.
Set its cosine along that cue to 0.20 below the corrected reading, clipped
to ±0.99. At a cosine of 0.9999 or higher there is too little independent
direction to keep. Retire that one summary and use the updated lexical
score until another example restores the comparison. The spelling pair,
file format and decoding cost stay the same. See the [reversal checks](benchmarks.md#changing-a-confirmed-choice)
for the effect on neighboring phrases.

During speech search, `Page::features` reads the cached states along the
hypothesis immediately before the proposed alias. An unready state or
incompatible layer width leaves only the lexical score. When both directions
exist, subtract the literal cosine from the name cosine. Differences within
0.001 fall back to the lexical decision, which needs a score below −0.45 to
restore the literal words. Otherwise the sign chooses a reading and three
times the difference, limited to ±1, adjusts its score. A weak margin below
0.15 in magnitude on a complete contested alias lets the current field break
the tie if the topic strengths differ by at least 0.75. A prefix of the alias
cannot supply missing sounds. The acoustic distance limit applies both ways.

The prefix check can start from the name itself when the user has
explicitly reversed one unambiguous alias of a Latin name longer
than three bytes. A margin of −0.15 or lower can restore the original
words on an exact name match. A loose sound match still requires the
stronger margin below −0.45 to propose a different alias. In a fresh
field a disputed entry accepts only its own spelling or confirmed
readings. A wider match cannot consume a character adjacent to an
intact Latin name or alias, unless the full span was itself confirmed.

The optional fifth field in the spelling memory stores the lexical weights
and a reversal flag in v2. The v3 form appends two 128-byte vectors and a
one-byte count for each. A v2 row still works and acquires these summaries
on subsequent edits. Unknown or malformed features leave the spellings and
counts usable. Forgetting a pair removes its coefficients and summaries.

### Long speech

Work must not grow with the length of a dictation. After 12 seconds `recording.rs` settles the text
up to the end of a sentence that has at least four more seconds behind it, and later recognition
starts there, with the settled text as context. The model writes a word up to half a second after it
began, so the cut goes into the quietest moment between the two words. Without any such end, a
comma or the longest gap has to do after 24 seconds. No sound is dropped before its text is settled.

### Hints

When recording starts, `Session::speech_hints` collects the text before the cursor and the learned
names. If the cursor cuts through a Latin identifier, address or measurement,
drop the fragment on the left from this prefix and from the submitted line's
topic votes. A field snapshot or an in-sync cursor tracker can show the cut.
Review can still compare the whole edit. Text on the right never completes the
prefix. For single-line fields the prefix may include the two most recent lines
submitted within ten minutes. It is capped at 128 characters in total. The
frontend sends it on the private socket immediately before
`start`. A helper skips lines it does not know, so the two can be of different age. An explicit
empty list takes precedence over the saved one, so a forgotten name disappears at once.

For XIM the plugin sends an empty `before` followed by `transient` and
`start`. The helper uses only the fixed technical vocabulary and discards
any turn ID or permission to archive this request. A bare `start` retains
the original behavior for older clients. An older helper may still use
`words.txt` and desktop names. The typing decoder shares the built-in
dictionary and clears its search cache when switching vocabulary sources.

At the next lookup the helper drops familiarity scores for names absent
from that request. The X-ASR predictor and habit caches use pairs of tokens
as keys. Previews can share these scores within a recording. Finishing or
cancelling the recording clears both maps and the language model prefix
cache. This releases entries without guaranteeing erasure from process memory.

The frontend removes unconfirmed dictation from the nearby name list. A separate
`topic` line carries up to 12 temporary terms. Each of the last eight dictations
or separately submitted typed lines contributes one vote per spelling from
its last 512 characters. Previews and repeated reads of a field have no vote.
The detector recognizes standalone Latin names, isolated two-word phrases and
two to four Han characters matching a less common dictionary word. A whole
word with internal capitals can also count within an English sentence.
Two-letter initials must be uppercase in both turns. These exceptions apply
only to temporary hints. The filters for stored names stay the same. A term
needs two distinct turns, including one of the last four. Votes from newest
to oldest are worth 5, 3, 2, 2, 1, 1, 1 and 1 eighths of a nearby term.
A confirmed edit retires the old spelling immediately and contributes 12,
10, 8, 6, 4, 3, 2 or 1 eighths on its own. Take the stronger of these two
signals, capped at 12 eighths. A missing or invalid `strengths` line leaves
the old uniform weight. Repetition alone never establishes a permanent
correction. A change of field clears both the votes and previous lines.
Entries expire after ten minutes.

### Spoken measurements

A complete typed or corrected measurement can supply its spelling immediately.
Keep the case of metric prefixes and require the same value and scale in the
original phrase when aligning an edit. The number and unit together are a
temporary field hint. `measure.rs` accepts short values with up to four digits
before the decimal point and three after it, and a small set of unit symbols.
It rejects paths and identifiers. A pair such as `16bit/44.1kHz` supplies two
independent hints.

The speech helper checks at most four such forms, nearest first. A complete
candidate with the same number, scale and surrounding words can get up to
ln(10) extra points for a unit within one phone. The current line can veto
the bonus by mentioning the competing words. On the first mention after a
numeric value and metric letter, a confusable two-character unit can earn at
most one point in either direction. `Page::contrast` compares only the changed
characters using states already evaluated in the beam. Missing scores or a
language deficit greater than ln(10) disable the bonus. The spelling of a
known quantity is applied only to an exact reading of the chosen hypothesis.
Its timestamps stay grouped so later settling cannot split the number.

### Optional edit samples

With both microphone and edit capture enabled, `Session::note_recording` receives the
turn number and a snapshot taken immediately before `commitString`. The edit tracker
keeps the original dictation and in-memory length and hash checks for the text on
either side. It can group eight adjacent recordings on the same line, up to 4,096
bytes and five minutes from the first commit. A changed boundary, an untrackable
cursor in a client without surrounding text, or a field change stops association.
The original recording and `final.txt` stay immutable.

Enter and Ctrl+Enter compare the current line to the original. Starting another
dictation can send a provisional comparison. An empty replacement list withdraws
an earlier draft when the user undoes a change. A submitted comparison closes the
turn. Losing focus never promotes a draft. The input method sees an Enter event
when the client forwards it, and cannot verify what the application eventually sent.

Matching removes common ends before a bounded alignment. Keep at most four short
replacements and reject additions, pure deletions, spans across two recordings,
incomplete words and arbitrary numbers. A recognized measurement must retain its
value and scale. A short phrase with at least three unchanged units and a common
syllable can qualify for replay at a wider sound distance. This never relaxes
the spelling or acoustic learning rules. All three paths can use a shared lazy
reverse index of dictionary character pronunciations, ordered by frequency.

The helper pins both opt-in files at microphone start. After a successful clip
write it retains at most eight receipts on that connection. Under the archive
lock it checks the original directory, consent, transcript digest, offsets, draft
ownership and remaining budget. It writes a private temporary file and renames
it to `kotovox-edits.tsv`. The single UTF-8 row contains `KVE1`, the SHA-256 of
`final.txt`, `sent` or `next`, and triples of byte offset, old text and replacement.
An old clip without a live receipt cannot acquire a new annotation.

`--edits bench` builds partial references in memory only for submitted edits.
It compares normalized character distance to the original and to a new local
decode, ignoring punctuation, spaces and case. A second count requires the
same ordered runs of alphanumeric characters with exact case and boundaries.
Replay has current local words
and memory, without the original field or its live pronunciation feedback.
See [reproducible checks](benchmarks.md#post-commit-edit-samples).

### Optional pronunciation learning

The frontend assigns an opaque, nonzero turn number at microphone start when
pronunciation learning or edit sampling is enabled. It sends the number before
the regular hints and tracks consent separately for each channel.
The helper separately verifies consent, a live microphone request and support
for commit acknowledgements. File decoding and replay cannot enroll a speaker.
Both ends ignore unsupported optional messages from a newer peer.

On `committed`, the helper can keep a trace for one result. It retains up to
eight recent traces, each with the last three recognition windows. A trace
contains the submitted text in memory, token offsets, times and quantized
encoder features. Superseded previews are replaced. When the next window
overlaps the previous one, retain a boundary timestamp for the last complete
word and drop the superseded feature frames from the older trace. A text
rewrite after alignment makes the affected recording or window ineligible. Audio capture for
replay has its own consent switch. Learning never reads that archive.

The normal review path in `Session` emits the number and word pair only for
a confirmed, acoustically different correction. Switching fields discards
pending reviews. A helper never starts to handle a correction. A running helper
requires the same connection, turn number, consent generation and an edit
within five minutes of submission. The sound must have complete token
boundaries in one retained window. Replaying a confirmation for the same
turn and pair has no effect.

For a repeated word the frontend can append an `at=BYTE` field to the
feedback line. The position is relative to the original dictation. It is
available only on submission with one outstanding turn, no prior revision
and one change. The entire turn with that one replacement must occur
exactly once in the current line. Surrounding words never enter this
message. The helper checks the bytes, identifier boundaries and timing at
the supplied position. It never falls back to another occurrence. Older
helpers ignore the extended message. Without a position the word must
still be unique. Recognition itself continues to require a unique span
when comparing candidate pronunciations.

The encoder produces a 512-dimensional vector every 40 ms. Center these vectors
within the window, normalize and quantize. Pool the beginning, middle and end
of the word separately. A 5–60 frame span yields 1,536 signed bytes. Average
successive observations with the template, giving a new observation at least
one eighth of the weight. Reject an update outside a twofold duration range
or with mean cosine below 0.30. Normalize each band again after averaging.
The oldest updated pair leaves when the table exceeds
64 entries. The version in the binary header binds the data to this encoder
and representation. Changing either requires a new format version.

The decoder completes its normal search first. A template applies only when
the corresponding spelling and alias are still present in the active name
list. It cannot affect an explicitly contested pair or two identical phonetic
readings. Candidate durations must be within a factor of two. Average the three
cosine similarities. Also try trimming a single 40 ms frame inside either
or both word edges, with a penalty of 0.01 per frame. Every shorter span
must still satisfy both duration checks. Enrollment uses the full span.

After two consistent observations, one syllable can speed up or slow down
independently. If the fixed comparison reaches 0.30, try moving each of
the two internal boundaries one frame in either direction, or two for a
span of at least 12 frames. Keep all three bands nonempty and in order.
Require a cosine of at least 0.50 in each adjusted band. Subtract 0.005
per frame of movement from the mean, in addition to any edge penalty.
Only the score changes. Enrollment, the template format, the word's
outer limits and the retention rules stay the same.

A score above 0.75 provides up to one score point to
an existing complete hypothesis with the exact replacement and identical text
everywhere else. Search pruning, token timing and the winner for an unrelated
sentence stay independent of the profile. This deliberately misses words that
have already fallen out of the final beam.

The voice helper owns all persistence. A private directory lock guards each
read or update, and the writer publishes by rename. Contention or unusable
data skips the update. Disabling invalidates the consent generation. Clearing
also deletes the profile file. Learning neither changes the model files nor
requires a scheduled job.

## Left out on purpose

Cloud services, rewriting by a large model, nightly training, text predictions, themes and a
settings window. They cost memory, trust or attention, and typing works without them.
