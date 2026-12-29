# Choosing a local dictation model

Open **Settings → Speech** to change the speech engine. Check the model size,
choose Download if needed and wait for the ready message. Switching to
another model keeps previously installed models. A separate setting controls
the optional local AI polish.

| When you dictate | A useful first choice |
| --- | --- |
| General text, short prompts and everyday names | Keep **Parakeet Standard**. It uses 671 MB. |
| Romanian or a mix of English and Romanian | Try **Parakeet · Dec 2026** (660 MB). It detects the language. Switch back to compare the same sentences. |
| A single language you can specify | Both **Canary** builds (Pro) take a source language. For Romanian text, try **Canary · Dec 2026**, choose Romanian and leave translation off. |
| Repeated unusual names and project terms | Correct a specific spelling in **Dictionary**. Keep the engine that best recognizes the rest of the sentence. |

## Translate or keep the original language

**Home** shows the current speech route. Choose it to open the corresponding Speech control. For translation, select **Canary**, choose the language you will speak, then switch on **Translate into English**. Check **You speak** and **Keebye writes**. For example, Romanian → English produces English, while Romanian → Romanian preserves the original language.

Once Canary is selected, open the Keebye menu in the menu bar or Windows tray.
The submenu shows the spoken language and adds **→ English** when translating.
Choose **Translate into English** to switch between dictation and translation,
or choose any of the 25 spoken languages. The next recording uses the new
choice without reloading Canary. Choosing English or another engine clears
translation.

To move between two languages, use **Switch to…** at the top of the
Canary menu. It remembers the previous spoken language and its output.
For example, after Romanian translation and then English dictation, choose
**Switch to Romanian → English** to translate again. Choose **Switch to
English dictation** to go back. Picking Romanian from the regular list
while dictating in English keeps translation off. Both choices keep
your current Canary version.

If access lapses during translation, the preference stays saved and dictation
pauses. Restore access, or turn off **Translate into English** or choose
Parakeet in **Settings → Speech** for ordinary dictation. Check numbers, names and dates before sending a translation.
Translated text skips commands, snippets and automatic rewrites. If the
recorder reports lost audio, Keebye withholds the translation and asks
you to repeat it. A dropped word can reverse an instruction.

## Check the installed speech files

If a downloaded engine stops working, open **Settings → Speech** and
select **Check files**. Keebye reads the local files and checks them
against the published model checksums. This takes no network access.
If a file is damaged, select **Repair** to allow a download. The app
keeps intact files and reuses verified downloads where possible.
A check temporarily pauses new recordings. A failed check blocks that
model and leaves a small marker in its directory. On restart Keebye
checks flagged files locally when preparing that model. If the files
have been restored, the marker clears without a download. When the model
folder is read-only, Keebye tries to save the marker under its settings
folder using a hash of the directory path. If neither location is
writable, repair the model before restarting.

Checking files confirms the model on disk. Microphone and input
permissions are separate. On Free, the check applies to the available
Parakeet model and leaves your saved Canary preferences in place.

## Words that are fillers in another language

Cleanup takes out “um” and “uh”. In German and Portuguese “um” is an
ordinary word. Choose every language you dictate in under **Settings →
Speech**, in **Languages you speak**. “Um” then goes only where it stands
between pauses, where you say it twice or in a sentence that is clearly
English. Right before a number it stays, because a lost “um” in “Treffen um
14 Uhr” is worse than a filler in “um 5 chairs”. If you chose Portuguese and
not English, it stays between pauses too: “Um, talvez dois.” If you never
chose a language, Keebye goes by the languages of your computer and English.
Apple Speech hears only the language of your Mac, so with it that one counts.

## Correcting what you heard

Choose **Correct** on a recent dictation in Home or History. Select the
misheard text or enter a phrase. Check the highlighted matches and choose
**Copy corrected text** for one use, or **Save to Dictionary** for future
dictations. Neither action rewrites the saved history entry or text in other
apps. Use **Dictionary** to find, edit or remove a rule.

For a translated entry, edit the English text and copy the corrected
version once. This leaves the original translation in History and
creates no automatic rule. Review a copied correction before sending it.

In Dictionary, enter a spelling and open **Try a sentence**. The highlights
show where that replacement would apply. The example stays local and
leaves History unchanged. Close **Try a sentence** to clear the example.
Choose **Add** or **Save** to keep the rule.

Rules match whole words or phrases, ignoring case. A rule for a name also
corrects its possessive, such as “Kristy’s”. A word joined to another by a
hyphen or a slash, as in “Kristy-led”, is left alone. More specific phrases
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

In Terminal mode, read every command that deletes, moves or
overwrites files before you press Enter. Keebye types the command and has no
way to undo it. A few phrases need care:

- Say one folder per `rm`. A second full path goes on with the first: “rm
  dash rf dist slash tmp slash old” is `rm -rf dist/tmp/old`.
- Say “and and” or “semicolon” before the next command. After a full stop
  only a command that deletes ends. `mv`, `cp`, `chmod` and `chown` take the
  next words as more names.
- A single letter at the end can be an option: “rm part dash f” is
  `rm part -f` and deletes `part`, not `part-f`.
- “double greater than” adds to a file. “two greater than” overwrites it.
- Say the underscore in a variable: “dollar build underscore dir” is
  `$BUILD_DIR`, but “dollar build dir” is `$BUILD dir`.

## Evidence from 1,531 recordings

Measured December 21–22, 2026 on an Apple M2 with 16 GB of RAM. These are
offline recognition tests with public audio. They exclude the
microphone, an active desktop session, app-specific hints, personal
dictionaries, AI polish and paste. The columns count substitutions,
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
| Quiet ending | 36 / 48 | 1,355 | 594 → 212 | 393 → 110 |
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
| Standard, one pass | 18.41% | 37 / 260 |
| Standard, current | 15.74% | 40 / 260 |
| December, one pass | 17.71% | 58 / 260 |
| December, current | 14.87% | 53 / 260 |
| Canary, one pass | 51.13% | 48 / 260 |
| Canary, current | 16.43% | 51 / 260 |
| Max (FP32), one pass | 16.65% | 57 / 260 |
| Orukeet int8, local | 13.89% | 20 / 260 |
| NVIDIA Parakeet TDT 0.6B v3, published predictions | 16.43% | 54 / 260 |
| Whisper large-v3, published predictions | 16.51% | 52 / 260 |
| ElevenLabs Scribe v2, published predictions | 16.34% | 93 / 260 |

Here 51 recordings run over 45 seconds. The one-pass rows use the earlier
whole-recording decoder. The current rows use the client with bounded
segments. The largest change was in Canary, where long answers could
end early when the decoder ran out of space.

Compared with its one-pass run, December made 222 fewer word errors.
Of the 55 samples, 32 improved, 17 got worse and six tied. **Five fewer
technical values** were exact. A lower word error rate still leaves room
for mistakes in a path, argument or package name. Check those before
running a command. The new December–Standard difference was −0.87
percentage points with a paired 95% resampling interval by recording of
−1.86 to +0.10. The results are too close to pick a winner on this set.

The last three rows rescore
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

### Long prompts and pauses

Keebye keeps a recording of up to 45 seconds together. Longer recordings
are split near quiet points with separate rules for [Parakeet](../src-tauri/src/stt/parakeet_ort.rs)
and [Canary](../src-tauri/src/stt/canary.rs). A part that only holds a pause
has no words and is left out. If a part with sound at the level of the speech
returns no words, Keebye stops instead of treating the remaining pieces as a
complete instruction. A recognizer can still skip words within an individual part.

For a stress test we joined read-speech recordings with 200 ms gaps.
Each row covers four composites, two each in English and Romanian.
The table counts word errors before and after splitting, using the same
source recordings. These are final recognition passes with translation
off. A microphone session can process some audio during earlier pauses.

| Target length | Words | Standard | December | Canary |
| --- | ---: | ---: | ---: | ---: |
| 50 seconds | 494 | 88 → 67 | 43 → 28 | 71 → 21 |
| 125 seconds | 1,244 | 347 → 273 | 203 → 129 | 762 → 90 |
| 277 seconds | 2,762 | 2,000 → 392 | 497 → 213 | 2,427 → 150 |
| All 12 composites | 4,500 | 2,435 → 732 | 743 → 370 | 3,260 → 261 |

The longest assemblies run to 288 seconds. The two sets of composites
also informed the choice of cut points. They reuse public clips so they
do not expand the number of independent recordings above.

### Translation and recognition time

On Apple silicon the CPU build shares up to four threads for the speech
encoders and disables busy waiting. Parakeet’s small feature and decoding
steps remain single-threaded. We compared this setup with the
previous runtime defaults on an M2, keeping the model and inputs fixed.
For Canary we used ten English and ten Romanian recordings for dictation,
then translated the same ten Romanian recordings to English. We ran each
combination twice with the order reversed on the second run.

| Warm engine call | Runs per configuration | Median before → after | 95th percentile before → after |
| --- | ---: | ---: | ---: |
| Dictation | 40 | 1,271 → 1,059 ms | 2,843 → 2,419 ms |
| Romanian to English | 20 | 1,427 → 1,324 ms | 2,598 → 2,207 ms |
| Both | 60 | 1,366 → 1,168 ms | 2,776 → 2,418 ms |

All 60 pairs returned identical text and token sequences. Of the 20
translation calls, 17 were faster with the shared pool. Total process CPU
time, including two loads per configuration, fell from 303 to 205 seconds.
The latency rows exclude loading, microphone capture, paste and user
interface delays. These small samples on one machine describe the tested
workload. Timing varies with the recording, processor and other apps.

### Caching work inside the decoder

We then compared the original Canary decoder in `cfb9615` with the
[optimized one](../src-tauri/src/stt/canary/decoder.rs) in `fb3b07b`.
Both used the same shared CPU pool, quantized weights and gain
normalization. In this separate experiment we sampled ten recordings per
language by duration from the English and Romanian sets above. We
dictated each of the 20 clips and translated the ten Romanian clips.

| Warm engine call | Pairs | Median before → after | 95th percentile before → after | Faster calls |
| --- | ---: | ---: | ---: | ---: |
| English dictation | 40 | 1,060 → 855 ms | 3,694 → 2,343 ms | 34 |
| Romanian dictation | 40 | 2,036 → 1,518 ms | 3,762 → 2,668 ms | 38 |
| Romanian to English | 40 | 1,866 → 1,396 ms | 3,415 → 2,178 ms | 38 |
| Combined | 120 | 1,651 → 1,282 ms | 3,762 → 2,506 ms | 110 |

Each build ran those 30 calls in four fresh processes on the same M2.
Each process warmed up on the first three seconds and then the full
Romanian fixture. Those two calls are excluded from the latency rows.
We reversed both the build order and the clip order and timed gain
normalization through recognition.
All 120 pairs returned identical, nonempty text. The 95th percentile
uses the nearest rank. Total CPU time across launches, including model
loading, fell from 551 to 383 seconds. The highest process memory
footprint rose from 1,669 to 1,775 MiB. Both measurements come from
`/usr/bin/time -l`. These numbers exclude key handling, recording and
insertion. Compare within each experiment because machine load varied
between them.

### Switching between the two exports

A separate run used all six possible orders of three configurations.
We reused the 30 clip and language combinations above, giving six
observations of each combination per configuration. Numbers in this
table are the median and 95th percentile in milliseconds, in that order.

| Warm engine call | Earlier decoder | Optimized, same model | December export |
| --- | ---: | ---: | ---: |
| English dictation | 901 / 2,624 | 659 / 1,757 | 665 / 1,691 |
| Romanian dictation | 1,603 / 3,067 | 1,182 / 2,225 | 1,071 / 1,978 |
| Romanian to English | 1,550 / 2,647 | 1,153 / 1,920 | 978 / 1,865 |
| All 180 calls | 1,333 / 2,710 | 1,004 / 1,960 | 931 / 1,882 |

The two decoders for the original model produced the same text on all
180 calls. Switching from the optimized decoder to the December export
reduced translation time in 45 of 60 paired calls and changed the output
in 42. The December export also used more peak memory, 1,848 MiB against
1,763 MiB for the optimized decoder. Both used about 498 seconds of
process CPU time. The earlier decoder used 1,689 MiB
and 714 seconds. All 540 calls returned text. Six repetitions of a clip
measure timing variability, so the accuracy comparisons below count
each recording once.

### What changes in translation

Both Canary models keep the source language and translation switch when
you move between them. The [December export](https://huggingface.co/istupakov/canary-1b-v2-onnx/tree/dde2d9c2f15edb274b8751790c1437e361594838)
is a separate 1.05 GB download. An existing installation keeps its model
until you choose a different one. You can switch back without downloading
the earlier model again.

We replayed the same 387 Romanian development recordings against the parallel
English references for 147 distinct written sentences. The columns compare
two exports of the same model family. In a separate check, optimizing the
original decoder left all 387 of its translation results unchanged.

| Romanian input | Canary | Canary · Dec 2026 |
| --- | ---: | ---: |
| Romanian dictation, word error rate | 9.23% | 8.35% |
| Romanian → English, BLEU | 30.16 | 31.19 |
| Romanian → English, chrF++ | 57.27 | 58.17 |
| Empty translations | 1 | 0 |
| Shared integers preserved as digits | 62 of 67 | 63 of 67 |
| Selected acronyms preserved | 13 of 21 | 11 of 21 |

SacreBLEU 2.5.1 scored the translations using mixed-case BLEU with the 13a
tokenizer and chrF++ with word order 2. Both measure overlap with a
reference. Neither measures the percentage of translations with the right
meaning. We counted standalone integers written as digits in both the
source and English reference. The acronym check looked for preselected
terms in the output, including WiFi. These are small diagnostic samples.

A nonempty translation can be wrong. On the clip that returned no text
with the first model, the December model supplied an unrelated phrase.
Keebye asks you to check the language or repeat the phrase when a voiced
recording has no translation. Review names, numbers and technical terms
before you act on a translation.

We also checked the first eight distinct development prompts with an English
alignment in each of 25 [FLEURS](https://huggingface.co/datasets/google/fleurs)
languages. The sample overlaps the Romanian set above. All four models
returned text for each of the 200 dictations. On 192 non-English translation
attempts, each version delivered 191 translations. The original model left
the same Romanian recording blank. The December model started repeating
a fragment on one Greek recording. The client rejected the unfinished
translation. Counting both missing answers as empty predictions gave
25.21 BLEU and 53.53 chrF++ for the original, compared with 25.83 BLEU
and 53.99 chrF++ for December. Both exports gave the same text on each
of 49 repeat checks with a regional tag and its primary language code.

| Raw dictation | Word edits over 3,989 reference words |
| --- | ---: |
| Parakeet Standard | 722 (18.10%) |
| Parakeet December | 503 (12.61%) |
| Canary with the source language selected | 404 (10.13%) |
| Canary December with the source language selected | 352 (8.82%) |

These checks cover switching languages, scripts and translation direction.
Eight prompts per language cannot establish accuracy for individual
languages or accents. Pooled scores depend on the language mix and text
normalization.

### How the CPU decoder reuses work

Canary predicts a sequence of tokens. In the original int8 decoder, parts
of the cross-attention calculation used the same audio on every step.
The [CPU implementation](../src-tauri/src/stt/canary/decoder.rs) evaluates
those parts once per audio block. It passes their outputs to each token
step and discards them at the end of the call. A change of recording,
language or direction starts with a fresh state.

This uses the existing [pinned ONNX export](https://huggingface.co/istupakov/canary-1b-v2-onnx/tree/7a5091cce4a32c051058999c6316c2376f81bd08)
of [NVIDIA Canary 1B v2](https://huggingface.co/nvidia/canary-1b-v2)
by istupakov, available under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
The transformation partitions the decoder graph while keeping the original
weights and operations. [Other Canary exports](https://huggingface.co/collectiveai/canary-1b-v2-onnx-split-int8)
also separate the audio projections from the token steps. Keebye reads
ranges from the installed decoder, with no second download, extra cache
on disk or Python dependency in the desktop app. A different decoder,
an unsupported split or an accelerated build uses the full decoder graph.
Both paths require a real end token. A repetition stop, invalid prediction
or exhausted token budget discards the incomplete instruction.
An inference error never triggers a second automatic attempt.

Developers can regenerate the byte ranges and the SHA-256 checks for
both graphs with Python and `onnx==1.20.1`. Set `KEEBYE_CANARY_DIR` to
the directory containing the verified model files.

```sh
python scripts/canary_plan.py "$KEEBYE_CANARY_DIR/decoder-model.int8.onnx" src-tauri/src/stt/canary/plan.json
git diff --exit-code -- src-tauri/src/stt/canary/plan.json
cargo test --locked -p keebye --lib cached_decoder_matches_original_after_language_and_direction_changes -- --ignored --test-threads=1
```

The test explicitly requires the optimized path. It compares the Romanian
and English public fixtures with the original decoder, translates Romanian
into English and then switches back to Romanian on the same loaded model.

The December export stores 16 key/value slices where the earlier model
stored 10 hidden-state slices. It uses its own full graph. The client
reads the cache dimensions from each decoder and resets the cache for
each new input. Set `KEEBYE_CANARY_DECEMBER_DIR` to the verified December
files to check the same language changes on both models.

```sh
cargo test --locked -p keebye --lib decoder_matches_original_after_language_and_direction_changes -- --ignored --test-threads=1
```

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

These tests exclude recording startup, key-release latency and clipboard
integration. Individual microphone results will vary.
