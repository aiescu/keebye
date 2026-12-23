# Romanian speech fixture

`fleurs-ro-satellite.wav` is Google FLEURS, Romanian (ro_ro), dev split, recording `10587194258101695785.wav` from [the dataset at revision 70bb2e84](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data/ro_ro). The corpus is distributed under [Creative Commons Attribution 4.0](https://creativecommons.org/licenses/by/4.0/). See [Conneau et al., FLEURS (2022)](https://arxiv.org/abs/2205.12446).

The clip is the full original reading converted to 16-bit PCM, 16 kHz mono and renamed. It is a test input only. It is separate from the synthetic English reading and the locally generated speech in `stt_eval`.

The test checks a few words, Romanian diacritics, and that toggling English translation changes the result. It cannot evaluate general listening accuracy on its own.

# A profile of Keebye 0.2.0

`0.2.0` holds the settings file and the history of that version, with made-up entries. `src-tauri/src/app_state/upgrade_tests.rs` checks that this version still opens them.
