# Trust boundaries and local data

This is the detailed reference behind the [security policy](../SECURITY.md).
It lists what each part of Kotovox trusts, what it reads, what it keeps and
for how long. To report a vulnerability, follow the policy instead.

For everyday settings and how to delete local files, see
[Privacy and local files](guide.md#privacy-and-local-files).

- The typing library runs in fcitx5. Treat local models, dictionaries, configuration,
  build dependencies and the voice executable as trusted inputs. Install data from a
  trusted source and replace mapped files by rename. Editing them in place can crash fcitx5.
- The desktop application supplies sensitivity flags. Switching a field to
  password or sensitive cancels unfinished text. A candidate click is
  valid only for the focused field and its current list. Without these flags
  an input method cannot reliably tell that a field contains secrets.
  Disable the input method when entering secrets into an unmarked field.
- In our GTK 3 XIM test, a password entry did not deliver the sensitive flag.
  Kotovox treats XIM as transient. It can still show preedit, candidates and
  dictation. With both components updated, personal candidate rankings,
  saved corrections, pronunciation templates and desktop hints are excluded.
  Kotovox does not carry earlier text into the next composition, change
  personal memory, send correction feedback or authorize test capture there.
  Use a direct keyboard layout for secrets. This restriction is specific to
  XIM. Missing surrounding text alone does not disable learning.
- A new candidate list in a scaled, embedded XIM view can trigger one local X11
  pointer query to disambiguate the caret position. The plugin checks geometry
  and the desktop scale. It never subscribes to pointer movement, stores pointer
  positions, captures pixels or sends these values to the speech process.
- Voice uses a separate local process. It runs with the user's permissions and is not
  sandboxed. Use the voice-disabled installation on systems where recording is prohibited.
- `kotovox-voice --status` checks the installed helper's mode and three opt-in
  markers. It skips the sample archive contents, profiles and spelling memory.
  It prints no local paths or sample counts. Its output can still disclose which
  settings you enabled. Keep it private.
- Explicit local test capture (`kotovox-voice --samples on`) retains microphone audio and
  both decoder and submitted text in plaintext. Anyone running as the same user can read it.
  Disable with `kotovox-voice --samples off`, then remove the test-samples directory shown
  by `--samples status` to erase stored samples. Exclude it from sync and backups. It may
  contain unmarked secrets and nearby voices. The runtime never uploads the archive.
  With sample capture enabled the frontend can also supply a relative duration
  from key release to submission. `--samples timing` aggregates duration files
  without opening any recorded audio or text.
- Optional replacement capture (`kotovox-voice --edits on`) requires microphone samples
  and separate consent. New eligible clips can contain plaintext words supplied by
  typing or pasting after dictation. The plugin sends a turn number, submission stage
  and up to four short replacements with original byte offsets. It omits the field,
  field identifiers and keystrokes. Matching is heuristic and can misclassify a rewrite.
  Keep this off when working on confidential material. A provisional annotation can
  survive a lost focus or helper exit, and is excluded from `--edits bench`.
  `--edits off` stops capture and keeps old files. `--edits clear` also removes the
  application's edit annotations. `--samples off` disables both capture switches.
  Starting a new sample collection never renews edit capture, even if a
  previous shutdown was interrupted. To opt in again, run `--edits on`.
  Before sending a replacement, the plugin checks the original turn on
  the same connection and compares both opt-in files to their metadata
  at recording start. The helper independently checks its pinned handles.
  Both kinds of samples share the 256 MiB budget and use 0700 directories and 0600
  files. Only an explicit replay command reads archived audio for evaluation.
  `--edits bench --stock` still reads the private replay archive but excludes
  spelling memory, desktop hints and pronunciation profiles. The local
  `--pronunciation` comparison checks the existing opt-in on each eligible
  clip. Replays cannot enable learning or enroll a new example.
- Pronunciation learning is a separate, per-user opt-in. With `kotovox-voice --learn on`,
  the helper temporarily retains token timing, encoded audio features and submitted
  text for up to eight recent microphone turns in memory. Pronunciation feedback
  contains a turn number and the corrected pair. When the same word occurs
  more than once, a verified replacement can include its byte offset within
  that dictation. The offset stays in memory. No application coordinates or
  surrounding text are part of the correction message. An edit must arrive
  within five minutes on the original connection. Replays and canceled requests
  cannot create templates. Changing fields drops the frontend's pending review.
  The plugin checks the learning switch separately before sending this
  feedback. A new activation cannot accept earlier turns. Keep this directory
  private and avoid hard links to the switch or profiles.
- The helper stores up to 64 quantized acoustic templates, durations, observation
  counts and SHA-256 indices of word pairs in
  `${XDG_STATE_HOME:-$HOME/.local/state}/kotovox/pronunciations/` (or under
  `KOTOVOX_STATE`). The directory uses mode 0700 and files use 0600. This data
  is unencrypted. A hash can reveal guessed words, and the features may identify
  a speaker. The ordinary spelling memory separately contains plaintext words.
  Use `kotovox-voice --learn off` to suspend matching and updates on future
  requests, or `--learn clear` to also erase stored templates. Neither command
  erases ordinary word memory or replay files. An in-flight recognition may
  finish with its original settings, but an interrupted consent period cannot
  later commit a new template.
- On each recording the frontend sends the helper up to 128 characters before the cursor,
  up to eight nearby names, 12 weighted temporary terms, one field-local
  pair of two-character words, 64 learned names, 64 corrections and 32
  chosen words over a private socket. They never go on the command line. The helper drops the surrounding text after
  recognition. Submitted text has the opt-in retention described above. Expected words
  may remain in memory until the helper exits after five idle minutes.
- To learn from corrections and to understand the next sentence, the frontend keeps up to
  eight dictations of a line, up to 128 characters from each of the two most
  recently submitted lines and candidate terms from up to eight turns in the
  same input context. A turn is a dictation or a separately submitted typed
  line. Terms can include short measurements. These hints stay in memory.
  Entries older than ten minutes are ignored. Changing fields or marking the field
  sensitive clears this context. The boundary depends on the application's focus
  events. Repetition alone never updates persistent vocabulary. While comparing an edit,
  the frontend can inspect up to 1,024 UTF-8 bytes on each side of the cursor. The right
  side is limited to the same line and is excluded from the next recording's prefix.
  A confirmed correction uses at most 16 preceding characters at the edit itself,
  including when the cursor was moved to the left of the edit.
  After a keyboard switch, only an unhandled Return in the same focused field can
  complete a pending comparison while another method is active.
- To expect the right names, the helper reads the names of installed applications from
  their desktop files, of locally developed input methods from their installed Fcitx
  registrations, of the user's running programs and the folders they work in from
  `/proc`, and of folders with a Git repository up to two levels below the home folder. It
  does not open any other file there, and it neither stores these names nor sends them
  anywhere.
- A remembered choice is stored in plaintext in the user's state directory. File permissions
  do not protect it from other processes running as that user. This includes names
  learned from typing, and for corrected dictations the word as it was heard and as it was
  meant, up to 64 bytes each. A correction may include 128 signed coefficients,
  a reversal flag and up to two summaries of model activations from the preceding
  text. Each summary holds 128 signed bytes and an observation count. These values
  can reveal information about earlier text. Treat them as personal data.
  A name may be offered in other fields.
- CLI conversion, transcription and optional typing reports deliberately show text.
  Use invented examples for bug reports. For speech evaluation, run
  `kotovox-voice --bench FILE --stock`. This mode skips local settings, word lists,
  learned choices and discovery of applications, processes and project names.
  Clearing only the settings and state paths still allows desktop discovery in
  a regular run. Reports show totals, but errors can include input paths.
  A partitioned benchmark reads all listed WAVs to check for duplicate audio
  in memory, including when you select a single split. Treat manifests as
  private local files. Only use trusted ones and keep them out of bug reports.
