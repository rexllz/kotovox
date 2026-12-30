# Projects that informed Kotovox

Work we compared and what we took from it. Being listed here does not mean its
code is used, or that its authors endorse Kotovox. The [third-party notices](../THIRD_PARTY_NOTICES.md)
describe what the installer actually fetches.

## Typing and candidate ranking

| Project | What we learned |
|---|---|
| [Fcitx5 Nuiro](https://github.com/tsubaki39/fcitx5-nuiro) and [Evil-1](https://huggingface.co/tsubaki39/Evil-1) by tsubaki39 | Our closest reference for combining word frequency with neural scores and pricing alternative Pinyin spellings. Kotovox searches by position in the typed input so a Latin word can compete with a sequence of Han characters. |
| [Fcitx 5](https://github.com/fcitx/fcitx5) and [Rime](https://github.com/rime/librime) | How Linux clients expose context and candidates, and how to keep dictionaries separate from the frontend. |
| [Rime Ice](https://github.com/iDvel/rime-ice) and [Wanxiang](https://github.com/amzxyz/rime-wanxiang) | Dictionary curation and pronunciation choices. The installer uses selected Rime Ice files. |
| [ggml](https://github.com/ggml-org/ggml) | GGUF and block quantization as a reference for testing the CPU implementation. |
| [Karukan](https://github.com/togatoga/karukan) | A reusable Rust conversion core behind platform-specific input methods. |
| [Chime](https://github.com/tyrchen/chime) | Treating voice, typing and shared vocabulary as one interaction. Its benchmarks also informed early local testing. |
| [Lime](https://github.com/xushengfeng/lime) | How Pinyin constraints can guide a language model during search. |
| [Project Key](https://github.com/KoukeNeko/Project-Key) | How to discuss model size and report the circumstances of a benchmark. |
| [Youmo](https://github.com/Sraw/youmo-ime) | The importance of stable candidate order between keystrokes. |
| [Mitsume](https://github.com/sizumita/mitsume-engine) | Separating possible readings in the lattice from the model that ranks them. |

Further reading: Yanxiang Zhang and co-authors,
[_Neural Search Space in Gboard Decoder_](https://arxiv.org/abs/2410.15575).
Its discussion of on-device decoding helped frame our latency measurements.
Kotovox's 10 ms P95 target is a project goal.

## Speech

| Project | What we learned or use |
|---|---|
| [X-ASR](https://github.com/Gilgamesh-J/X-ASR) | The speech model: Chinese and English in one sentence, with punctuation, on a CPU. An [independent comparison](https://github.com/Miri-Labs/MoMo-Agent/pull/2) of more than twenty models on such speech found no significant difference to [FireRedASR2](https://github.com/FireRedTeam/FireRedASR2S), which is seven times as large. So we kept the model and improved what is around it. |
| [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) | The current X-ASR ONNX export and our former beam search backend. The [comparison](benchmarks.md#comparing-linux-speech-engines) at `161aba8` used Kotovox’s earlier decoder from `20cf4d9`. |
| [vibevibe](https://github.com/jeffliulab/vibevibe) and [Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR) | CPU transcription of mixed Mandarin and English. The earlier comparison used the sherpa-onnx implementation and the [Wasser1462 ONNX export](https://github.com/Wasser1462/Qwen3-ASR-onnx). |
| [rten](https://github.com/robertknight/rten) | Runs the model in Rust, without a native library. |
| [Hex](https://github.com/anomalyco/hex) | Let users supply names and terms before recognition starts. |
| [Voxtype](https://github.com/peteonrails/voxtype) | Integrating dictation with Wayland and releasing an idle model. |
| [Vinput](https://github.com/vinput-universe/vinput) | Showing an evolving transcript in the Fcitx preedit area. |

### Weighing sound against meaning

Speech recognition is an old example of the noisy channel: find the text that explains the sound
and also makes sense. A modern model does both at once and cannot be told what makes sense *here*.
[Hybrid Autoregressive Transducer](https://arxiv.org/abs/2003.07705) (Ehsan Variani and co-authors)
and [Internal Language Model Estimation](https://arxiv.org/abs/2011.01991) (Zhong Meng and
co-authors) show how to take the reading habits of a transducer away again, by asking it without
any sound. That makes room for a better reader. Ours is the typing model, which is there anyway.
We have not seen hesitations, false starts, pauses and names treated as part of the same search, so
the prices for them are our own.

### Names and words that sound alike

| Work | What we learned |
|---|---|
| [Contextualization with phonetic retrieval](https://arxiv.org/abs/2409.15353) from Apple, [PARCO](https://arxiv.org/abs/2509.04357), [hotword retrieval](https://arxiv.org/abs/2512.21828) and [CLAR](https://arxiv.org/abs/2603.25460) | Look for names by their sound first, then let the context decide. Long lists do harm otherwise. |
| [PERL](https://arxiv.org/abs/2412.03230) and [pinyin-aware correction](https://arxiv.org/abs/2409.13262) | Most mistakes in Chinese have the right sound. |
| [Contextual strings](https://developer.apple.com/documentation/speech/analysiscontext/contextualstrings) from Apple and [PHOEBE](https://research.google/pubs/phoebe-pronunciation-aware-contextualization-for-end-to-end-speech-recognition/) from Google | Give context for one recording, and care about pronunciation. |

### Learning from use

[Wispr Flow](https://docs.wisprflow.ai/articles/4052411709-teach-flow-your-words-with-the-dictionary)
adds words to its dictionary when somebody corrects them. **tyrchen** documents how
[Chime](https://github.com/tyrchen/chime) uses in-place edits to connect typing with dictation and
treats early evidence as a hint. [Fcitx5 Nuiro](https://github.com/tsubaki39/fcitx5-nuiro)
illustrates how preceding text and local choices complement each other on Linux.

Kotovox goes on from there: it also learns in applications that do not report their text, it keeps
what was heard together with what was meant, it tells a misheard word from a change of mind by the
sound, and it forgets what turns out wrong.

## Using outside material

A design reference and a software dependency are different kinds of credit. Check
the upstream license before copying code, examples, data or documentation.
[Chime](https://github.com/tyrchen/chime/blob/main/LICENSE) and
[Tensa](https://github.com/tyrchen/tensa/blob/master/LICENSE) have additional
restrictions. Kotovox ships its own [small, reproducible checks](benchmarks.md).
Please keep outside test corpora, recordings and per-case outputs outside this repository.
