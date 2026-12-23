# Local STT models

Keebye downloads the default Parakeet-TDT 0.6B v3 model during setup and
checks the SHA-256 digest of every file. For development, you can also
download it to a separate directory and run the fixture tests offline.
Model weights stay outside version control.

## Required files

The int8 [Parakeet engine](src/stt/parakeet_ort.rs) loads four files.

- `encoder-model.int8.onnx`
- `decoder_joint-model.int8.onnx`
- `nemo128.onnx` (mel preprocessor)
- `vocab.txt`

## Source

Use the [pinned ONNX export](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/tree/96a516af41686ac16739edcdf3f3292d8cab5789).
The publisher sometimes replaces files under the same name. The URLs, sizes
and SHA-256 digests in [the downloader](src/model_fetch.rs) belong to the
same revision. When updating them, check both a clean download and a cached
one, then rerun speech and timestamp tests.

## Download

Run the opt-in network test from the repository root. It creates a new
directory, downloads and verifies every file, then verifies the cached copy.
Use a path that does not exist yet. Keep the directory for the fixture test.

```bash
mkdir -p models
KEEBYE_FRESH_DIR="$PWD/models/smoke" \
  cargo test --locked -p keebye --test model_download_live -- --ignored --nocapture
```

The default is the int8 Parakeet model. Set `KEEBYE_CHECK_MODELS` to a
comma-separated list of `parakeet`, `december`, `fp32`, `canary` or `qwen` to check other
bundles. Downloading all five takes about 6.2 GB.

Standard takes 670,619,706 bytes (671 MB, about 640 MiB). The optional December
export takes 660,162,990 bytes (660 MB). Choosing that export keeps the
Standard files available for switching back. See the [recognition results](../docs/dictation-quality.md).

## Running the fixture test

The STT fixture test is `#[ignore]`d by default (needs the model). Pass an
**absolute** model path (cargo runs tests with the crate dir as the working
directory, so relative paths resolve against `src-tauri/`).

```bash
KEEBYE_MODEL_DIR="$PWD/models/smoke/parakeet" \
  cargo test -p keebye --test stt_fixture transcribes_known_fixture -- --ignored --nocapture
```

For the [December 2026 export](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/commit/2b137ccbd5ba5421c1e1391a227af0ab94a9beb5),
download `december` in the network test above and set `KEEBYE_DECEMBER_DIR`
to its `december` subdirectory. Run `transcribes_december_fixture` to check
both text and word timing. The app stores this opt-in model separately in
`parakeet-v3-2026-12`. Its identically named files must stay together.
