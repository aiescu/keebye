# Local STT models

The local speech-to-text engine (`src/stt/parakeet_ort.rs`) uses
**Parakeet-TDT 0.6B v3 (int8, ONNX)** via the [`transcribe-rs`](https://crates.io/crates/transcribe-rs)
crate (ONNX Runtime, CPU). Model files are **not** committed — they live under
`models/` (gitignored). Download them before running the STT fixture test or the app.

## Required files

`ParakeetModel::load(dir, &Quantization::Int8)` expects these files in the model directory:

- `encoder-model.int8.onnx`
- `decoder_joint-model.int8.onnx`
- `nemo128.onnx` (mel preprocessor)
- `vocab.txt`

## Source

Hugging Face repo: [`istupakov/parakeet-tdt-0.6b-v3-onnx`](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx)

## Download

From the repo root:

```bash
mkdir -p models/parakeet-v3
BASE="https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main"
for f in encoder-model.int8.onnx decoder_joint-model.int8.onnx nemo128.onnx vocab.txt; do
  curl -sL -o "models/parakeet-v3/$f" "$BASE/$f"
done
```

(Or, with the Hugging Face CLI:
`huggingface-cli download istupakov/parakeet-tdt-0.6b-v3-onnx encoder-model.int8.onnx decoder_joint-model.int8.onnx nemo128.onnx vocab.txt --local-dir models/parakeet-v3`.)

The full int8 set is about 640 MB on disk, nearly all of it the encoder.

## Running the fixture test

The STT fixture test is `#[ignore]`d by default (needs the model). Pass an
**absolute** model path (cargo runs tests with the crate dir as the working
directory, so relative paths resolve against `src-tauri/`):

```bash
KEEBYE_MODEL_DIR="$PWD/models/parakeet-v3" \
  cargo test -p keebye --test stt_fixture -- --ignored --nocapture
```
