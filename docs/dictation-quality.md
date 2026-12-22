# Choosing a local dictation model

Open **Settings → Speech** to change the speech engine. Check the model size,
choose Download if needed and wait for the ready message. Switching to
another model keeps previously installed models. A separate setting controls
the optional local AI cleanup pass.

| When you dictate | A useful first choice |
| --- | --- |
| General text, short prompts and everyday names | Keep **Parakeet Standard**. It uses 671 MB. |
| Romanian or a mix of English and Romanian | Try **Parakeet · December 2026** (660 MB). It detects the language. Switch back to compare the same sentences. |
| A single language you can specify | **Canary** (Pro) takes a source language. For Romanian text, choose Romanian and leave translation off. |
| Repeated unusual names and project terms | Correct a specific spelling in **Dictionary**. Keep the engine that best recognizes the rest of the sentence. |

## Translate or keep the original language

**Home** shows the current speech route. Choose it to open the corresponding Speech control. For translation, select **Canary**, choose the language you will speak, then switch on **Translate into English**. Check **You speak** and **Keebye writes**. For example, Romanian → English produces English, while Romanian → Romanian preserves the original language.

Once Canary is selected, open the Keebye menu in the menu bar or Windows tray.
The submenu shows the spoken language and adds **→ English** when translating.
Choose **Translate into English** to switch between dictation and translation,
or choose any of the 25 spoken languages. The next recording uses the new
choice without reloading Canary. Choosing English or another engine clears
translation.

If access lapses during translation, the preference stays saved and dictation
pauses. Restore access or choose Parakeet in **Settings → Speech** for ordinary
dictation. Check numbers, names and dates before sending a translation.
Translated text skips commands, snippets and automatic rewrites.

## Correcting what you heard

Choose **Correct** on a recent dictation in Home or History. Select the
misheard text or enter a phrase. Check the highlighted matches and choose
**Copy corrected text** for one use, or **Save to Dictionary** for future
dictations. Neither action rewrites the saved history entry or text in other
apps. Use **Dictionary** to find, edit or remove a rule.

Rules match whole words or phrases, ignoring case. More specific phrases
take priority. Replacements do not feed subsequent replacements. A phrase
can include a product name corrected by the app or words joined after
filler removal when standard cleanup can reproduce the displayed sentence.
If a previous rule or AI rewrite produced the text, edit the original rule
or enter the words the recognizer actually hears. Correction rules change
the output text. They do not train the speech model.

When a coding agent is the target, say an explicit flag such as
“use dash dash all dash features” for `Use --all-features.` The same prompt
in a regular text editor is prose. Review the draft, in particular file
paths and switches, before pressing Enter.

## Evidence from 1,531 recordings

Measured December 21, 2026 on an Apple M2 with 16 GB of RAM. These are
offline, single-pass recognition tests with public audio. They exclude the
microphone, an active desktop session, app-specific hints, personal
dictionaries, AI cleanup and paste. The columns count substitutions,
deletions and insertions divided by reference words. Lower is better.

| Raw engine output | English read speech · 1,089 clips | Romanian read speech · 387 clips |
| --- | ---: | ---: |
| Parakeet Standard | 512 / 20,138 (2.54%) | 1,826 / 8,746 (20.88%) |
| Parakeet December | 469 / 20,138 (2.33%) | 1,172 / 8,746 (13.40%) |
| Parakeet Max (FP32) | 468 / 20,138 (2.32%) | 1,152 / 8,746 (13.17%) |
| Canary, fixed source | 542 / 20,138 (2.69%) | 807 / 8,746 (9.23%) |
| Orukeet v0.1.0 int8 | 573 / 20,138 (2.85%) | 1,684 / 8,746 (19.25%) |

Max uses about 2.55 GB. On these two sets it made one fewer English
error and 20 fewer Romanian errors than December, which uses 660 MB.
Canary was given the correct source language for each recording.
Parakeet and Orukeet used automatic language detection.
Orukeet is a local [OpenWhispr-compatible model](https://huggingface.co/oruk/orukeet).
These results cover the recognizer alone. An application can add formatting,
personal vocabulary and other behavior.

The December model improved 244 Romanian clips and regressed on 31. In
English it improved 96 and regressed on 51. The rest had equal error
counts. Relative to Standard the Romanian change was −7.48 percentage
points, with a paired 95% resampling interval from −8.46 to −6.50. The
English change was −0.21 points, with an interval from −0.39 to −0.06.
Recordings of the same words are correlated. The resampling used 147
distinct Romanian prompts and 26 English reader groups, drawing groups
with replacement 10,000 times and recomputing pooled word error rates.
These intervals describe these collections, with limited speakers and
recording conditions.

### When speech gets quieter

The silence filter treats a quiet word differently from a steady fan.
It compares 20 ms frames with the quieter part of the recording and
leaves room for word endings. This kept exactly the same model input
on all 1,476 original English and Romanian read-speech recordings.

We joined pairs of those recordings at different levels. The first
48 pairs placed a quieter recording last. A separate 168 pairs put
the quieter voice first or last at 2.5–24% amplitude, with gaps up to
600 ms. Another 216 controls used noise instead of the second voice.

| Stress case | Inputs changed | Reference words in changed inputs | Standard errors before → after | December errors before → after |
| --- | ---: | ---: | ---: | ---: |
| Quiet ending | 35 / 48 | 1,315 | 570 → 196 | 371 → 103 |
| Separate start and end cases | 60 / 168 | 2,391 | 1,273 → 629 | 1,126 → 264 |
| Noise controls | 3 / 216 | 72 | 16 → 16 | 11 → 12 |

Only the affected recordings contribute to the last three columns.
Of the 60 changed cases in the second row, 51 improved and three
worsened with Standard, while 54 improved and two worsened with
December. These are deliberately difficult edits of public recordings.
They show the effect of trimming and cannot estimate how often a
real microphone loses a word.

### Technical dictation

All 55 recordings in the `technical_it_dev` subset of
[VoiceCodeBench](https://huggingface.co/datasets/yunqi1766/voice-code-bench/tree/43083d88be5f610f514bf4d8977c1d839965a610)
were reserved for evaluation. This set contains 7,839 acoustic-reference
words and 260 annotated technical values. A model can recognize the spoken
words in a path and still miss its written spelling.

| Output | Word error rate | Exact technical values |
| --- | ---: | ---: |
| Standard, local | 18.41% | 37 / 260 |
| December, local | 17.71% | 58 / 260 |
| Orukeet int8, local | 13.89% | 20 / 260 |
| NVIDIA Parakeet TDT 0.6B v3, published predictions | 16.43% | 54 / 260 |
| Whisper large-v3, published predictions | 16.51% | 52 / 260 |
| ElevenLabs Scribe v2, published predictions | 16.34% | 93 / 260 |

The December–Standard difference was −0.70 percentage points. The paired
95% interval by recording spans −2.96 to +1.41 points. This set gives no
clear overall winner between those two models. The last three rows rescore
the dataset's [released predictions](https://huggingface.co/datasets/yunqi1766/voice-code-bench/tree/43083d88be5f610f514bf4d8977c1d839965a610/baselines/predictions)
using the same scorer. No provider requests were made. Their recording
preparation and decoder settings may differ.

For this subset only, lowercase the acoustic reference and hypothesis and
tokenize with `[a-z0-9]+(?:'[a-z0-9]+)?`. Compute word-level edit distance.
Count each exact canonical string with case and punctuation preserved,
excluding matches touching a word character or hyphen on either side.
Cap repeated matches at the annotated multiplicity within the recording.
This extra literal-match count is specific to this check. See the
[dataset card](https://huggingface.co/datasets/yunqi1766/voice-code-bench/blob/43083d88be5f610f514bf4d8977c1d839965a610/DATASET_CARD.md)
for official metrics.

### Recognition versus cleanup

Replaying the **same Standard transcripts** through the previous rule set
(`a921a07`) and the updated rules separates formatting changes from the
choice of speech model.

| Set | Previous rules | Updated rules |
| --- | ---: | ---: |
| English read speech | 520 / 20,138 | 511 / 20,138 |
| Romanian read speech | 1,826 / 8,746 | 1,826 / 8,746 |
| 25 short synthetic fixtures | 16 / 238 | 12 / 237 |
| 72 synthetic developer and everyday prompts | 43 / 619 | 26 / 619 |

The synthetic sets were used during development. Their voices and vocabulary
are limited. In particular, December produced **17** errors after cleanup on
the 25 short fixtures compared with **12** for Standard. The closest accepted
reference can vary in length between runs. Read-speech errors also miss
punctuation, capitalization and whether the pasted instruction is safe to run.

### Measurement details

- [Mini LibriSpeech, SLR31](https://www.openslr.org/31/), dev-clean-2, and
  [Google FLEURS](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd),
  ro_ro development split, third TSV field. Both CC BY 4.0. Preserve full
  utterances as mono 16 kHz PCM16. Use the same WAV files for every engine.
- Load the [pinned models](../src-tauri/README-models.md) on CPU, normalize
  gain and call the client's engine once per recording. Parakeet uses the
  client decoder, default silence trim and Latin output. Canary uses the
  corpus language with translation disabled. Orukeet uses sherpa-onnx
  2.0.4, offline NeMo transducer, greedy decoding, two CPU threads and the
  original PCM scaled to floats.
- For read speech and internal fixtures, use [the word scorer](../src-tauri/src/stt/wer.rs).
  Lowercase, fold Romanian cedilla variants, remove apostrophes, treat other
  punctuation as separators and pool edit counts over reference words.
  The cleanup replay uses the prose lexicon with no personal entries,
  followed by standard rule-based cleanup.
- The [short-clip test](stt-accuracy.md) can be run locally with generated
  fixtures. Its reference condition trims and pads the source WAVs. The
  table above uses the full original recordings, including their silence.

None of these scores measures recording startup, key-release latency,
clipboard integration or accuracy for a specific person's microphone.
