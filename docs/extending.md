# Adding a model or language

The input method knows its models through two traits. Everything else stays as it is.

## Another typing model

*Same architecture* (Llama, one token per character, tied embeddings, `Q8_0`): replace
`typing.gguf`. Nothing to compile. `Llama::load` explains what it does not support.

*Anything else*: implement `LanguageModel` from `kotovox-core/src/lm.rs`.

| Method | Meaning |
|---|---|
| `search_capacity()` | maximum number of new states a search can reserve initially |
| `begin(context, reserve)` | start after some text, return its state |
| `append(state, token)` | add a token, cheap, no computation yet |
| `evaluate()` | run the model for everything added |
| `log_probs(state, tokens, out)` | read probabilities |
| `extend_search()` | optionally increase the budget of the current speech search |
| `clear()` | discard the current text and all reusable states |

The default `extend_search` keeps the original budget. A model that can
grow must preserve existing handles and return the new **total** number
of states the search may append. Long recordings can ask again. If the
remaining space is insufficient, the decoder restarts near the prefix
shared by the best guesses. Each restart uses `search_capacity()` again.

The search only needs scores for known text. A word-level model, an n-gram model or
a local test double works too. See the [core tests](../crates/kotovox-core/src/tests.rs).
Pass the model to `Converter::new`.

## Another speech model

*Same kind* (a stateless transducer in ONNX with 80 mel bands, 25 steps per second and two
pieces of context): try the files in a separate `KOTOVOX_DATA/voice`
directory. `transducer.rs` finds them by the beginning of their names.
Keep the encoder, decoder, joiner and vocabulary from the same export.
Use consecutive IDs in `tokens.txt`, starting with the blank control at
zero. The encoder emits one sequence of vectors. The decoder width must
match those vectors. Each joiner row must have one score per vocabulary
entry. A mismatch returns an error. Passing these checks cannot detect
weights paired with a different vocabulary of the same shape.

*Another transducer*: implement `Ear` from `kotovox-speech/src/decode.rs`. The search, the names
and everything learned stay as they are.

| Method | Meaning |
|---|---|
| `pieces()` | the units of text it writes; `Piece::parse` decides what each of them is |
| `steps()` | the length of the recording |
| `next(at, lasts)` | how likely every piece is at one step, after each pair of last pieces |
| `habit(last)` | the same without listening |

Find out what the model was given before the first word when it was trained (`BEGINNING`), and
whether it needs pieces that write nothing, such as `▁`. Mistakes there cost more than all weights
can repair. Also find out how much it can listen to at once (`MOST` in `recording.rs`).

*A model that only returns text*: implement `Ears` from `kotovox-speech/src/lib.rs`. It receives
16 kHz mono samples, the text before the cursor and the names to expect. Hesitations, false starts
and misheard names are then up to the model.

Weights belong to a model. Measure on recordings, and also on [recordings without any
speech](benchmarks.md#test-recordings): most models fill silence with words.

## Another language

| Language needs | Work |
|---|---|
| another Chinese layout (Shuangpin, Zhuyin) | a constructor next to `Scheme::pinyin` that fills the same table |
| another language with readings (Japanese, Cantonese) | the same, plus a dictionary of `text<TAB>reading<TAB>frequency` and a model |
| a language in Latin letters | a word list for `LatinWords`; no scheme |

`kotovox dict` compiles any dictionary in Rime format. One limit to know: an entry needs exactly
one syllable per character. Japanese words often break this rule and need a wider entry format.

## Another platform

Write a frontend that turns key events into `session::Key`, passes the text before the cursor as
`Surrounding`, and draws `preedit()` and `candidates()`. The
[Fcitx frontend](../crates/kotovox-fcitx/cpp/addon.cpp) is one example.
Its [C interface](../crates/kotovox-fcitx/cpp/kotovox.h) can be reused from Swift or C++.

## Before you finish

Measure with `kotovox bench` on data that the model was not trained on, compare with the current
default, and add the numbers to [benchmarks.md](benchmarks.md).
