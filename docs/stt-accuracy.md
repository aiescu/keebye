# Speech recognition: speed and accuracy

This is the original short-clip benchmark behind the README. For the later
comparison of the local engines on human recordings, see [Dictation quality](dictation-quality.md).

## Setup

- MacBook Air, Apple M2, 16 GB.
- Default engine: NVIDIA Parakeet-TDT 0.6B v3, int8, on the CPU. About 671 MB
  on disk.
- 25 short clips (2.5 to 4.5 seconds): 15 English, 10 Romanian. They mix
  ordinary sentences with developer speech such as "git push dash dash
  force", "app underscore state dot r s", Kubernetes, PostgreSQL, numbers and
  times.

The clips are made with the macOS `say` command (voices Samantha, Daniel and
Ioana), so they are not in the repository.
`src-tauri/tests/fixtures/stt_eval/generate.sh` builds them on a Mac from
`cases.json`, which holds the text, the accepted spellings and the key terms.

## Speed

| | Result |
|---|---|
| A 3.4-second English clip, median | 0.14 s (about 25 times faster than real time) |
| The same, limited to the efficiency cores (`taskpolicy -b`) | 0.7 to 1.6 s across runs |

The efficiency-core row is the slow case: what happens when macOS has moved
the app to the low-power cores.

## Accuracy

Word errors are counted as edits (wrong, missing or extra words) per 100
reference words, after lowercasing and removing punctuation. Where several
spellings are equally correct ("5432" or "five four three two"), the closest
one counts.

| Clips | Word errors per 100 words |
|---|---:|
| English, synthetic voices, clean | 3.4 |
| English, synthetic voices, mean of five recording conditions | 3.8 |
| English, synthetic voices, white noise at 20 dB | 6.1 |
| Romanian, synthetic voice, clean | 12.2 |
| Romanian, synthetic voice, mean of five recording conditions | 13.8 |
| English, one real speaker, 20 recordings full of technical terms | 21 to 23 |

The five conditions are: clean, speech starting on the first sample, 200 ms of
silence after the speech, white noise, and a long hold with three seconds of
room tone at the end.

## What these numbers do not show

- **Synthetic voices are easier than people.** No accent, no hesitation, no
  room, no microphone. The real-speaker row is the better guide to daily use,
  and it is one person on one microphone saying sentences dense with product
  and tool names.
- **The set is small.** With 145 English reference words, one word is 0.7
  points; small differences are noise.
- **One machine.** Older and slower computers have not been measured.
- **Romanian has one voice**, and most of its errors are English technical
  words inside Romanian sentences.
- Parakeet in full precision, Canary and Apple's speech engine were not
  measured in this run.

A custom dictionary entry for the names you use is the most direct way to
bring your own error rate down.

## Run it yourself

With the default model downloaded by the app:

```bash
sh src-tauri/tests/fixtures/stt_eval/generate.sh
KEEBYE_MODEL_DIR="$HOME/Library/Application Support/com.keebye.app/models/parakeet-v3" \
  cargo run --manifest-path src-tauri/Cargo.toml -p keebye --release --example stt_eval -- shipped
```

To inspect one pass of the current rule-based path with the default engine,
run the following after generating the clips. Each stage reports its own
word count and whole-term matches. The accepted reference can differ by stage.

```bash
KEEBYE_MODEL_DIR="$PWD/models/smoke/parakeet" KEEBYE_EVAL_RUNS=1 \
  cargo run --locked -p keebye --release --example stt_eval -- shipped-default --reference -v
```

See [model setup](../src-tauri/README-models.md) for the smoke-test directory.
Use only clips you intend to display with `-v`.
