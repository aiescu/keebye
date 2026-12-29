# Local AI polish

With `polish_mode = "local_llm"` (Pro), the final text of a dictation is
cleaned by Qwen3-1.7B (Q4_K_M, ~1.28 GB) running on device through
`llama-cpp-2` (llama.cpp, Metal). Otherwise the rule-based
`keebye_core::cleanup` pass runs. The design follows OpenWhispr's local cleanup
(MIT; see `THIRD_PARTY_NOTICES.md`).

## Where the code is

| Part | File |
| --- | --- |
| Prompt, budgets, output stripping and validation (model-free, unit tested) | `crates/keebye-core/src/polish_prompt.rs` |
| Fidelity guard (word overlap, negation, flags, quantities, loops) | `crates/keebye-core/src/fidelity.rs` |
| llama.cpp runtime, resident context, prefix reuse | `src-tauri/src/polish/llm.rs` |
| Load state for the UI (`off`, `loading`, `ready`, `failed`, `unsupported`) | `src-tauri/src/polish/mod.rs` |
| Selection by setting, background load | `AppPolisher` in `src-tauri/src/app_state/cleanup.rs` |
| Probe: raw output, final text, latency on real dictations | `src-tauri/examples/polish_probe.rs` |

## How one dictation is cleaned

1. **Prompt.** OpenWhispr's cleanup prompt as the system message ("the speaker
   is never talking to you", cleanup and conversion rules, four examples, an
   output contract) plus a same-language rule, then three worked examples as
   real chat turns (Keebye's addition: with the system prompt alone,
   Qwen3-1.7B mostly echoed the transcript, fillers included). The transcript
   goes in the user turn between `<transcript>` tags followed by "Output only the cleaned
   transcript." The assistant turn opens with an empty `<think></think>` block,
   which is what Qwen3's template emits for `enable_thinking=false`.
2. **Prefix reuse.** One llama context lives as long as the model. Its KV
   cache keeps the last prompt; each dictation reuses the longest common token
   prefix, so the ~740-token system prompt and examples are evaluated once (at
   load) and only the transcript is prefilled.
3. **Decoding.** Greedy (OpenWhispr pins cleanup to temperature 0). The token
   budget is `2 × transcript tokens + 24` (max 768) and the deadline is
   `900 ms + 45 ms × transcript tokens` (max 6 s).
4. **Validation** (`polish_prompt::accept`). Fall back to the rule-based
   cleanup when the model did not end its turn (truncated), the deadline
   passed, the output is empty after stripping, it equals the input unchanged,
   it is the transcript twice, or the fidelity guard rejects it. The guard
   rejects outputs that drop more than half the spoken words, lose the end of
   the dictation, drop more than one word in five or more than three words
   however long the text is, grow past 2 × input + 4 words, loop, or add more
   than `1 + words / 6` words the speaker never said (so "what's the capital of
   france" → "The capital of France is Paris." is rejected). Two new words in a
   row that replace nothing, a new word at the end and one that stands alone
   ("Sure!") are too many as well, so a label such as "Here is the cleaned
   transcript:" or a closing "Thank you." that nobody said triggers fallback.
   "And", "so" and other words that join sentences in nine languages do not use
   up the three when a long sentence is broken up, for up to `3 + words / 10`
   dropped words in all. Stutters and spoken punctuation do not count as
   dropped. Neither does a word with another one in its place, so one word
   swapped for another passes ("Tuesday" for "Thursday", or "who wrote hamlet"
   → "Shakespeare wrote Hamlet."), nor a word that is said again elsewhere:
   "open the door close the window open the window" → "Open the door, close the
   window." passes. A sentence of up to three words can still go, and so can a
   small word that matters ("almost", "except", "maybe", "if"). Added emoji and
   bold marks are not noticed. Fillers and what the speaker took back
   ("thursday no wait friday") may come on top, up to `6 + words / 10` words in
   all, as long as the correction itself stays. "Um" and "er" must stay where
   they can be a word of a language the person chose, as in the German "um 14
   Uhr" and "er kommt". They may go where the sentence, or a text around it
   that shows no other language, has English words ("deploy um tomorrow"), even
   if the rule-based cleanup keeps them in doubt. Joined forms (`parse_config`,
   `src/config.rs`) and figures for spoken numbers are not counted as new.
   The words that both texts say equally often must come in the same order, so
   "anna owes bob money" cannot become "Bob owes Anna money", nor "is it ready"
   become "It is ready". A question that only loses its first word still passes
   ("did you pay the bill" → "You paid the bill."). A cleanup that moves
   "please" or a day to another place falls back too.
   Additional checks reject changes to recognized negation, command flags and
   quantities, including signs, scales, AM/PM markers, units, rates and
   direction words close to a number. For example, "5 ms" becoming "5 s" or
   "increase" becoming "decrease" beside an amount triggers fallback. Supported
   spellings include "five milliseconds" and "5 ms", "january fifteenth" and
   "January 15", "fifteen thousand dollars" and "$15,000", "one hundred twenty"
   and "120", "room one twenty" and "room 120", "5:30 p.m." and "5:30 PM".
   Spelled-out numbers and month names are recognized in English only, so
   "fünfzig" becoming "fünfzehn" passes, and dollars and euros are the only
   known currencies. Unit names are recognized in English and Romanian, metric
   ones also in languages that spell them alike ("Milligramm", "kilomètres").
   Known gaps are Celsius and Fahrenheit, and names in other languages
   ("Stunden" becoming "Minuten"). Negations are recognized in the languages
   the app offers, also at the beginning of a word ("unable", "umuligt"). Known
   gaps are the Lithuanian "be", the Hungarian "se", the Italian "né", the
   French "personne" without "ne", Finnish past forms ("en mennyt"), endings
   ("useless", "arbeitslos", "lehetetlen", "mahdoton") and Greek words that
   begin with "α". A sentence with a negation keeps every word and value in its
   place. Only contractions ("don’t" for "do not"), hyphens, stutters and
   asides between commas (", like,") may change. Moving the negation from
   deleting one file to another triggers the rule-based fallback.
   These are conservative text checks. Read the result before submitting a
   command or a message, especially when the recognizer misheard the input.
5. An accepted output gets the rule-based filler/stutter strip (and, on a
   single line, a capital and full stop), so it is never less clean than the
   rule-based cleanup.
6. Every fallback logs `keebye: polish: using rule-based cleanup (<reason>)`.

## Lifecycle

- Keebye starts loading the model in the background when a signed-in Pro
  user selects **Local AI polish** and the download is present. If the file
  arrives later, warmup starts at the end of the download. Standard cleanup
  handles dictation during warmup or after a failure.
- The load includes a warm-up generation that compiles the Metal pipelines and
  leaves the system prompt in the cache.
- Switching to standard cleanup, turning off dictation, signing out or
  losing access releases the model. A load already in progress finishes
  before its result is dropped. Quitting drains inference and releases Metal
  resources before the native libraries shut down.
- On x86-64, llama.cpp is built for processors with AVX2, FMA, F16C and BMI2.
  Where one is missing the model is not downloaded, never loads and standard
  cleanup is used.
- `keebye_lib::polish::state()` reports `off`, `loading`, `ready`, `failed` or
  `unsupported`.
  Settings refreshes after `llm-polish-changed`. **Retry loading** reuses
  installed files. If the model has been removed, installation requires a
  separate download request.

## Probe and tests

```sh
KEEBYE_LLM_MODEL="$HOME/Library/Application Support/com.keebye.app/models/llm/Qwen_Qwen3-1.7B-Q4_K_M.gguf" \
  cargo run --manifest-path src-tauri/Cargo.toml --release --example polish_probe

KEEBYE_LLM_MODEL=... cargo test --manifest-path src-tauri/Cargo.toml \
  --release --test polish_model -- --ignored --nocapture
```
