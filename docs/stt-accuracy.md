# Local speech recognition: accuracy and speed

Measured 2026-11-25 on the owner's Mac (Apple M2, 16 GB). The question was
why on-device dictation is fast but not accurate enough, in English and
Romanian, and what can be fixed without giving up speed.

**Short answer.** Most English errors came from a decoding defect, not from
the model. transcribe-rs (0.3.11, and 0.3.12 on GitHub `main`) decodes
Parakeet-TDT as if it were a plain RNN-T: it throws away the duration the
model predicts at every step. Decoding with the durations cuts English WER
roughly in half (7.0 % to 3.8 % averaged over five recording conditions) and
removes runaway repeats such as "app und und und und und und und und und
underscore". That decoder is written and measured, but wiring it in needs two
lines in `src-tauri/Cargo.toml` (outside this change's write set; see
"Wiring the TDT decoder"). The change shipped here cuts long leading and
trailing silence before Parakeet. Romanian errors are mostly the model's own
mishearing of English technical words inside Romanian sentences; Canary 1B v2
with a forced `ro` source language is the candidate fix, and it is not on
this Mac yet.

## What exists

| Engine | Setting (`stt_engine`) | On this Mac | Language control | Decoding options |
|---|---|---|---|---|
| Parakeet-TDT 0.6B v3, int8 (ONNX, CPU) | `parakeet_int8` (default) | yes, 640 MB at `~/Library/Application Support/com.keebye.app/models/parakeet-v3` | none: the model picks the language itself; `stt_language` is ignored | lead/trail silence padding only (transcribe-rs pads 250 ms lead by default); greedy only, no beam, no word boosting |
| Parakeet-TDT 0.6B v3, fp32 | `parakeet_fp32` | no (2.55 GB) | none | same |
| Canary 1B v2, int8 | `canary` (Pro) | no (1.03 GB) | forced per utterance from `stt_language` (25 languages, `ro` included), plus translate to English | language, translate |
| Apple Speech (`SFSpeechRecognizer`, on device) | `native` | built into macOS | one locale per recognizer (system locale) | none |

There is also a `ggml-small.en.bin` Whisper model under `~/.cache/whisper-cpp`,
but Keebye's build does not enable transcribe-rs's whisper-cpp feature, so it
was not used.

Apple Speech could not be measured: from a command-line binary the Speech
authorization is "not determined", and the first recognition request aborts
the process (exit 134, macOS privacy check). Measuring it needs a run inside
the signed app, or the terminal granted Speech Recognition access.

Only the Parakeet int8 model was available, so every number below is for
Parakeet int8. Nothing was downloaded.

## Method

**Evaluation set.** 25 utterances synthesised with macOS `say`, 16 kHz mono
PCM16 (`say -o … --data-format=LEI16@16000`): 15 English (voices Samantha,
US, and Daniel, UK) and 10 Romanian (voice Ioana). They mix dictation prose
with developer content: `git push dash dash force`, Kubernetes, PostgreSQL,
TypeScript, Claude Code, `app underscore state dot r s`, `get user by I D`,
`npm run build`, `docker compose up dash d`, numbers and times, and Romanian
sentences with English terms in them (commit, git push, Kubernetes,
PostgreSQL). Files: `src-tauri/tests/fixtures/stt_eval/` (`cases.json` holds
the spoken text, the accepted references and the key terms; `generate.sh`
rebuilds the WAVs).

**Synthetic voices are cleaner than real speech.** No accent, no
hesitation, no room, no microphone. Absolute WER on real dictation will be
higher; the relative comparisons between decoders and preprocessing are what
this set is for. Romanian has only one voice.

**WER.** Word-level edit distance divided by reference words, after
normalising both sides: lowercase, Romanian cedilla letters folded to
comma-below (`ş` to `ș`), apostrophes dropped, every other non-alphanumeric
character treated as a space. Each case accepts several equally correct
references ("5432" or "five four three two"); the closest one counts.
Totals sum errors and words over a language before dividing. Code:
`src-tauri/src/stt/wer.rs` (unit-tested).

**Recording conditions.** Each case's speech is cut out of the `say` file
(samples under about -40 dBFS at the ends removed), then rebuilt the way the
app hands audio over: silence in front, the speech, silence after,
`keebye_core::gain::normalize` (the app's `auto_gain`, on by default).

| Condition | Built as |
|---|---|
| clean | 300 ms silence, speech, nothing after (release on the last syllable) |
| lead 0 | speech from the first sample (first-word clipping check) |
| trail 200 | 200 ms after the speech (the app's release tail) |
| noise | white noise at about 20 dB SNR over everything |
| long hold | 500 ms + speech + 3 s of -60 dBFS room tone (tap mode, slow release) |

**Latency.** Wall time of one transcription (median of 3 runs per
utterance, then the median over utterances), and the real-time factor (RTF:
wall time divided by the recording's length). **Caveat:** other agents, a
virtual machine and a training job were running on this Mac throughout
(load average 30 to 225 on 8 cores). Absolute times are inflated and noisy,
up to 3x between runs of the same configuration. Compare configurations
within one condition (they ran back to back), and prefer the decoder-call
counts, which do not depend on load.

**Tools.**

- `src-tauri/examples/stt_eval.rs`: the shipped engines through
  transcribe-rs, all conditions plus engine padding, gain on and off, a
  quiet (-34 dB) input, and the trim shipped here.
  `KEEBYE_MODEL_DIR=… cargo run -p keebye --release --example stt_eval -- parakeet -v`.
  It also takes `KEEBYE_MODEL_DIR_FP32` and `KEEBYE_CANARY_DIR` once those
  models exist, and `apple` for Apple Speech where it is permitted.
- `src-tauri/tests/stt_eval_fixture.rs`: ignored-by-default regression guard
  (WER ceilings, and word positions after trimming) on the shipped
  `ParakeetOrt`.
- The decoder comparison ran in a scratch crate that compiles the in-tree
  `src-tauri/src/stt/{tdt,parakeet_tdt,trim,wer}.rs` files directly (it can
  depend on `ort`; Keebye cannot yet). Once the two dependencies are added,
  the same comparison runs in-tree.

## Results

### Parakeet int8, WER % (lower is better)

"Shipped" is Keebye before this change. "TDT" is the duration-following
decoder in `stt/parakeet_tdt.rs`. "Trim" is the silence cut shipped here.

| Condition | Lang | Shipped | + trim (shipped now) | TDT | TDT + trim |
|---|---|---:|---:|---:|---:|
| clean | en | 5.4 | 5.5 | 3.4 | 3.4 |
| clean | ro | 12.2 | 13.3 | 12.2 | 12.2 |
| lead 0 | en | 8.1 | 8.1 | 2.0 | 2.0 |
| lead 0 | ro | 11.1 | 11.1 | 11.1 | 11.1 |
| trail 200 | en | 4.1 | 4.1 | 3.4 | 3.4 |
| trail 200 | ro | 13.3 | 11.1 | 10.1 | 10.1 |
| noise 20 dB | en | 12.2 | 12.2 | 6.1 | 6.1 |
| noise 20 dB | ro | 21.1 | 22.2 | 21.1 | 21.1 |
| long hold | en | 5.4 | 6.1 | 4.7 | 4.1 |
| long hold | ro | 16.7 | 13.3 | 15.6 | 14.4 |
| **mean of 5** | **en** | **7.0** | **7.2** | **3.9** | **3.8** |
| **mean of 5** | **ro** | **14.9** | **14.2** | **14.0** | **13.8** |

With 145 English and 90 Romanian reference words, one word is 0.7 points
in English and 1.1 points in Romanian. Differences of one word are noise.

### Summary by engine and language

| Engine | Lang | WER (clean) | WER (mean of 5) | Median latency, clean | RTF, clean |
|---|---|---:|---:|---:|---:|
| Parakeet int8, shipped decoder | en | 5.4 % | 7.0 % | 285 to 508 ms | 0.08 to 0.13 |
| Parakeet int8, shipped decoder | ro | 12.2 % | 14.9 % | 260 to 393 ms | 0.07 to 0.11 |
| Parakeet int8, TDT decoder + trim | en | 3.4 % | 3.8 % | 356 ms | 0.10 |
| Parakeet int8, TDT decoder + trim | ro | 12.2 % | 13.8 % | 359 ms | 0.10 |
| Parakeet fp32 / Canary / Apple Speech | | not measured (not on disk / not permitted headless) | | | |

Utterances are 2.5 to 4.5 s long. Latency ranges are the spread between
runs under the load described above; in the same run the TDT + trim path
was 356 ms against 508 ms for the shipped path (English, clean). On a quiet
machine the earlier benchmark in `stt::default_engine` measured about
110 ms for a 2.5 s clip.

### What each knob did

- **Decoder (the big one).** transcribe-rs's loop takes the argmax over the
  vocabulary, drops the five duration logits that follow it in the joint
  output (8198 = 8193 tokens + 5 durations), advances one frame on a blank
  and never advances on a token. Parakeet-TDT was trained to jump ahead by
  the predicted duration, so it gets stuck: en06 came out as "app und und
  und und und und und und und underscore" (10 of 11 words wrong), and it
  invents words in long silence and noise. Following the durations fixed
  every repeat and halved English noise WER (12.2 to 6.1). It also skips
  silence instead of stepping through it: the decode step's median time per
  utterance fell from 65 ms to 38 ms over the 12 conditions of the sweep
  (the encoder, unchanged, is the larger part of the total).
- **Decoder variant.** The reference rule (`onnx-asr`, NeMo) also jumps by a
  token's own duration. With the int8 weights that dropped short words and
  syllables ("Thanks *for* the quick review" became "Thanks the quick
  review", "săptămâna" became "săptămâ"), in every variant where a token
  followed its duration and in none where it did not. The shipped rule
  (`stt::tdt::advance`): a blank follows its duration, which is what skips
  silence; a token moves on by at most one frame. Mean WER over the 12
  conditions of the decoder sweep (the five above plus engine padding,
  quiet input and trimming variants): transcribe-rs's loop en 5.8 %, ro
  14.1 %; reference TDT rule en 5.2 %, ro 16.6 %; the chosen rule en 3.8 %,
  ro 13.5 %. The reference rule is worse than doing nothing in Romanian, so
  this choice matters. Worth re-checking on fp32 weights.
- **First-word clipping.** None. With speech from the very first sample
  (lead 0), the TDT decoder scored 2.0 % in English; the shipped decoder's
  worse 8.1 % is the en06 repeat, not a lost first word. transcribe-rs's
  250 ms lead pad covers it, and the app's 500 ms pre-roll is on top of that.
- **Trailing pad** (`trailing_silence_ms`). 250 ms helped some conditions by
  one or two words and hurt others (TDT, trimmed long hold, Romanian: 12.2
  to 15.6; 500 ms was worse in three of four engine and language pairs).
  Not adopted.
- **Long silence.** Three seconds of room tone after the speech raised
  Romanian WER from 12.2 to 16.7 and nearly doubled the audio to decode.
  Trimming to 300 ms
  around the speech brought Romanian to 13.3 and cut latency by about a
  quarter (ro) to a half (en); with the TDT decoder it never hurt. Shipped.
- **Gain normalisation.** Keep it. With gain off, English WER rose from 5.4 to
  8.3; a -34 dB input with gain on scored like full level (4.7 / 13.3).
  No clipping was produced in any condition.
- **Language forcing.** Parakeet cannot be forced: its decoder has no
  language input, and transcribe-rs ignores `TranscribeOptions::language` for
  it. It recognised all ten Romanian sentences as Romanian. Canary's forcing
  (`stt::canary`) was checked by reading: it reads `stt_language` per
  utterance, clamps it to the 25 supported codes, and `ro` is among them, so
  a Romanian speaker needs `stt_language = "ro"` when using Canary (the
  owner's settings have `en`).
- **Vocabulary.** Parakeet has no hot-word or boosting input, so the only
  vocabulary path is after the fact: the user dictionary
  (`keebye_core::dictionary`, applied to every dictation) and project-name
  hints (`keebye_core::hints`). The remaining English errors are exactly that
  kind: "Cuba Needs" for Kubernetes, "PostGur SQL" for PostgreSQL. Dictionary
  entries such as `cuba needs → Kubernetes` fix them; no built-in list was
  added, because one tuned on a synthetic voice would mostly encode that
  voice. (Since then a small built-in list of Keebye's own product and agent
  names was added, tuned on the owner's real voice: see "Product names,
  terminal repair and the script guard" below.)

### Where Romanian still fails

Romanian errors concentrate in two sentences that embed English technical
words: "Baza de date PostgreSQL a căzut din nou aseară" became "Baza de
date post greșecile a căzută din noua țară" (5 of 10 words wrong), and
"Fă un commit și apoi git push" became "Fă un comit și apoi Gitpuși". The
other eight sentences have 3 errors in 70 words (4 %): "cubernetes",
"primiți" for "trimiți", and "oră" for "ora". No decoder or
preprocessing change moved those two sentences; they need a stronger model
(Canary with `ro` forced, or fp32), dictionary entries, or both.

## What changed

All inside `src-tauri/src/stt/`, `src-tauri/examples/`, `src-tauri/tests/`.

| File | Change |
|---|---|
| `stt/trim.rs` (new) | `speech_range`: from 300 ms before the first to 300 ms after the last voiced 20 ms frame, using the app's own voiced rule (`keebye_core::segment::voiced`, 8 % of the 95th-percentile frame); audio without measurable speech is left whole. Unit-tested. |
| `stt/parakeet_ort.rs` | `transcribe` and `transcribe_words` transcribe only `speech_range`; word positions are shifted back so they still index the caller's buffer (the look-ahead cuts recordings by them). |
| `stt/tdt.rs` (new) | The TDT frame rule, detokenisation and word timings, ONNX-free and unit-tested; identical spacing and word timings to transcribe-rs (checked word by word on a clip: same words, same times except the last word's end, one 80 ms frame later). |
| `stt/parakeet_tdt.rs` (new, **not in the module tree**) | `TdtParakeet`: the same three ONNX files and session builder as transcribe-rs, with the duration-following decoder. Waiting for the dependencies below. |
| `stt/wer.rs` (new) | WER with the normalisation above. Unit-tested. |
| `stt/mod.rs` | Declares `tdt`, `trim`, `wer`. |
| `examples/stt_eval.rs` (new) | Accuracy and latency evaluation over the fixture set. |
| `tests/stt_eval_fixture.rs` (new) | Ignored-by-default guard on the shipped engine. |
| `tests/fixtures/stt_eval/` (new) | 25 WAVs (2.8 MB), `cases.json`, `generate.sh`. |

Speed: the shipped trim never adds model work (it only removes audio) and
costs one pass over the samples. In the runs above it was neutral on clean
audio and cut latency by 25 to 45 % in the long-hold condition. The TDT
decoder makes the decode step about 40 % cheaper; total latency moves less
because the encoder dominates. Neither change makes anything slower.

In-repo check of the shipped trim (`tests/stt_eval_fixture.rs`, uncut `say`
files, digital silence, shipped `ParakeetOrt` against untrimmed transcribe-rs
on the same buffers), word errors:

| Buffer | Lang | Untrimmed | Trimmed (shipped) |
|---|---|---:|---:|
| 300 ms + speech | en | 13 / 145 | 14 / 145 |
| 300 ms + speech | ro | 11 / 90 | 11 / 90 |
| 500 ms + speech + 3 s | en | 19 / 145 | 15 / 145 |
| 500 ms + speech + 3 s | ro | 12 / 90 | 11 / 90 |

The test fails if trimming ever costs more than one word.

## Wiring the TDT decoder (changes outside this write set)

1. `src-tauri/Cargo.toml`, under `[dependencies]` (both crates are already
   in the build through transcribe-rs, at these versions, so nothing new is
   downloaded and the `accel` CoreML feature still unifies):

   ```toml
   ort = "=2.0.0-rc.12"
   ndarray = "0.17"
   ```

2. `src-tauri/src/stt/mod.rs`: add `pub mod parakeet_tdt;`.
3. `src-tauri/src/stt/parakeet_ort.rs`: hold a `parakeet_tdt::TdtParakeet`
   instead of `transcribe_rs::onnx::parakeet::ParakeetModel`.
   `load` becomes `TdtParakeet::load(model_dir, precision == Precision::Int8)`
   (keep the `accel` `set_ort_accelerator` call before it). `transcribe`
   returns `self.model.transcribe(&samples)?` (already trimmed f32).
   `transcribe_words` maps `self.model.transcribe_words(&samples)?` to
   `Word { text, start: offset + (start * 16_000.0) as usize, end: … }` and
   returns `Some(..)`.
4. Run `stt_eval_fixture` and lower its ceilings to the new numbers
   (about en 4 %, ro 13 %).

Steps 2 to 4 are in this lane's files; step 1 is not, which is why they
were not done here.

Optional, in `app_state.rs::AppStt::run`: gain is computed over the whole
buffer, silence included, so a long hold raises the gain. Trimming before
`gain::normalize` would make the level independent of how long the key was
held. Not measured, so not proposed as a fix.

## Product names, terminal repair and the script guard

Added 25 Nov 2026 after the owner's first demo (English speaker, also
Romanian; `languages = ["en", "ro"]`), where Parakeet wrote "Kibi" / "Kibai"
for Keebye, "Cloud Call did on A factory" for "Claude Code did on AI
Factory", "git push dez dezh force" and "git push there's there's force with
leash" for `git push --force…`, and once the whole command in Cyrillic
("Гит пуш даш даш форс").

### What changed

| Where | Change |
|---|---|
| `keebye_core::lexicon` (new) | Built-in product lexicon, always on, after the user dictionary and name hints (`session.rs`). Keebye, AI Factory, Claude Code / Desktop / Opus / Sonnet / Haiku, Codex, Gemini CLI, opencode, Aider. Whole words, case-insensitive, written in the name's own casing, punctuation kept. Forms that are also ordinary English need evidence: the model's own capitalisation mid-sentence ("on A factory", "that Cloud Call did"), or another agent/product name or a terminal in the same dictation. "codecs" stays codecs when the dictation is about media. A heard form the user mapped in their dictionary (key or replacement) is never touched. Amp and Droid are left out: ordinary words with no misheard form worth guessing. |
| `keebye_core::devtext` | At a shell prompt only: "dez", "dezh", "desh", "dush", Romanian "daș", "deș" and a pair of "there's" / "theres" are dashes (a pair is `--`; a lone one only inside a flag); "dashdash"; long flags heard as words after `--` ("force with leash", "for sweet leash", typed "--for sweet leash", "fors") become `--force-with-lease` / `--force`; "paipe" is `|`; "ket" / "gid" before a git subcommand is `git` ("ket" stays `cat` otherwise, as before); "Porsche" right after `git` is `push`; "Ridmi dot mdf" matches a real `README.md`. Prose to an agent is never shaped. |
| `keebye_core::script` (new) | `latin_only(languages)`, `is_latin(text)`, `to_latin(text)` (plain Cyrillic and Greek romanisation). |
| `stt/parakeet_ort.rs`, `stt/mod.rs` | With settings (`default_engine_with_settings`), the engine reads `languages` before each transcription; when every language is written in Latin letters, Cyrillic or Greek in the transcript is written out in Latin letters. Without settings (`default_engine`) nothing changes. |
| `stt/parakeet_tdt.rs`, `stt/tdt.rs` | Optional masking of non-Latin tokens during greedy decoding (`tdt::latin_mask`, `tdt::best_token`): measured, not used by the app (below). |
| `examples/stt_eval.rs` | `shipped` engine (Keebye's `ParakeetOrt`), `--reference`, `KEEBYE_EVAL_CASES` for a case directory outside the repo, and every row scored again after the lexicon. |
| `tests/stt_eval_fixture.rs`, `tests/fixtures/stt_eval/cyrillic_drift.wav` | Cyrillic regression (an English command in macOS's Russian voice, which Parakeet writes in Cyrillic) and a check that the guard changes no English or Romanian transcript. |

### Masking versus writing out

The vocabulary splits cleanly: 6429 Latin tokens, 1161 Cyrillic, 559
Greek, 44 with no letters. Masking the Cyrillic and Greek logits (and
control tokens such as `<unk>`) in the greedy loop does stop Cyrillic, but
on speech the model hears as Russian it loses the words: the decoder state
was steering towards Russian, and the best Latin token after the mask is
often a digit or a fragment. Writing the model's own Cyrillic out in Latin
letters keeps what it heard:

| Case (macOS voice Milena) | All scripts | Masked decode | Written out (shipped) |
|---|---|---|---|
| "Привет, это мой первый тест." | Привет, это мой первый тест. | 5, 101 test. | Privet, eto moy pervyy test. |
| "Гит пуш, даш даш форс, пожалуйста" | Гид Пуш, Дашдаш форс, пожалуйста. | . Push, Das, Fors, 12. | Gid Push, Dashdash fors, pozhaluysta. |

At a shell prompt the last one becomes `git push --force pozhaluysta`. On
the English and Romanian sets the three variants are word for word
identical (WER below). English in an English or Russian-accented voice
never came out in Cyrillic in these runs; the owner's Cyrillic transcript
could not be reproduced from the demo audio, so the guard is tested on the
synthetic drift only.

### Results

Parakeet int8, the "reference" condition (300 ms lead, gain), one run.
"+ lexicon" is the same transcript after `keebye_core::lexicon` (as the app
applies it, no terminal). Brand terms: a case's key terms found in the
normalised transcript.

| Set | Engine | WER | Terms | WER + lexicon | Terms + lexicon |
|---|---|---:|---:|---:|---:|
| synthetic en (15) | transcribe-rs decoder | 5.4 % | 17/19 | 5.4 % | 17/19 |
| synthetic en (15) | Keebye `ParakeetOrt` (TDT + trim) | 3.4 % | 17/19 | 3.4 % | 17/19 |
| synthetic ro (10) | transcribe-rs decoder | 12.2 % | 8/11 | 12.2 % | 8/11 |
| synthetic ro (10) | Keebye `ParakeetOrt` | 12.2 % | 8/11 | 12.2 % | 8/11 |
| owner's voice en (20 clips, about 320 words) | transcribe-rs decoder | 26.2 % | 4/16 | 23.8 % | 10/16 |
| owner's voice en (20 clips) | Keebye `ParakeetOrt` | 23.4 % | 5/16 | 21.2 % | 10/16 |

The Latin-only variants (written out, masked) scored exactly the same as
"all scripts" on every row above. The lexicon rewrote nothing in the 25
synthetic sentences.

On the owner's voice, by name (Keebye `ParakeetOrt`, before → after the
lexicon): Keebye 0/3 → 2/3 ("Kibai", "Kim Bai" fixed; "Kai" left), Claude
Code 0/3 → 2/3 ("cloud code", "Cloud Call"; "a code" left), AI Factory 0/2
→ 1/2 ("Air Factory"; the TDT decoder wrote "did on factory", which has
nothing left to fix), Codex 2/3 → 2/3 ("context" left), git command 2/3
(the clip came out "You git Porsche dash dash force", which terminal mode
now types as `you git push --force`; the leading "you" is narration in the
cut), "push to talk" 0/1, Parakeet 1/1.

**The real-voice set.** 20 clips of 3 to 10 s cut with ffmpeg from the
owner's 6-minute demo recording (narration plus a few dictations),
references from whisper `small.en` on each clip, brand names corrected by
hand. The audio stays outside the repository. Caveats: clip edges sometimes
cut a word, which costs both engines the same; the whisper references keep
fillers out while Parakeet writes "uh" and "um" (the app's cleanup removes
them when enhancement is on), so absolute WER is pessimistic. One of the
lexicon's six rewrites on this set may be wrong: "cloud code agents" became
"Claude Code agents" where whisper heard "code agents".

To re-run: put the clips and a `cases.json` like the fixture's in a
directory, then
`KEEBYE_EVAL_CASES=<dir> KEEBYE_MODEL_DIR=… cargo run -p keebye --release --example stt_eval -- parakeet,shipped --reference -v`.

### Wiring still needed (outside this lane's files)

`src-tauri/src/app_state.rs`, where the Parakeet engine is built
(`SttEngineKind::Parakeet(precision) => stt::default_engine(&dir, precision)`),
becomes

```rust
SttEngineKind::Parakeet(precision) => {
    stt::default_engine_with_settings(&dir, precision, Arc::clone(&self.settings))
}
```

Until then the script guard is off; the lexicon and terminal repair need no
wiring (they run in `keebye_core::session`).

## Recommended defaults

| Hardware | English | Romanian |
|---|---|---|
| 8 GB | Parakeet v3 int8 (640 MB), TDT decoder once wired | Parakeet v3 int8; add dictionary entries for the English terms you dictate |
| 16 GB and more | Parakeet v3 int8 (fastest; fp32 only if a measurement shows it more accurate) | Parakeet int8 for now; Canary 1B v2 int8 with `stt_language = "ro"` once measured on this set (expect it to be slower: an autoregressive 1B decoder) |

Apple Speech stays the zero-download fallback for English on a weak machine;
it binds one locale, so it does not suit mixed English and Romanian.

## Next steps

1. Add the two dependencies and wire `TdtParakeet` (above). Largest single
   accuracy win measured here.
2. Download and measure **Canary 1B v2 int8** for Romanian: Hugging Face
   `istupakov/canary-1b-v2-onnx`, `encoder-model.int8.onnx` (859 MB),
   `decoder-model.int8.onnx` (170 MB), `vocab.txt`, plus the Parakeet
   `nemo128.onnx` (about 1.03 GB total; the app's `canary_manifest` already
   knows the files). Run `KEEBYE_CANARY_DIR=… stt_eval -- canary`.
3. Download and measure **Parakeet v3 fp32** (`istupakov/parakeet-tdt-0.6b-v3-onnx`,
   `encoder-model.onnx` + `encoder-model.onnx.data` + `decoder_joint-model.onnx`,
   about 2.55 GB): does it fix the word drops of the reference TDT rule, and
   is it worth 4x the disk?
4. Record a small real set in the owner's voice (10 English, 10 Romanian,
   with the same developer phrases), and re-run: synthetic speech flatters
   every engine.
5. Measure Apple Speech from inside the app, or with Speech Recognition
   granted to the terminal (`stt_eval -- apple`).
6. Consider TDT beam search in `parakeet_tdt.rs` (NeMo's `maes`); small
   expected gain, real cost in latency.
7. Report the transcribe-rs decoding defect upstream (cjpais/transcribe-rs,
   `src/onnx/parakeet/mod.rs`, `decode_sequence`).
