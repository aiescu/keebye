#!/bin/sh
# Regenerates the evaluation WAVs from cases.json with macOS `say`
# (16 kHz mono PCM16). Needs the Samantha, Daniel and Ioana voices.
set -eu
cd "$(dirname "$0")"
python3 - <<'PY'
import json, subprocess
for c in json.load(open("cases.json"))["cases"]:
    subprocess.run(["say", "-v", c["voice"], "-o", c["id"] + ".wav",
                    "--data-format=LEI16@16000", c["say"]], check=True)
    print(c["id"], c["voice"])
PY
# Script guard (stt_eval_fixture::latin_only_speaker_never_gets_cyrillic):
# an English command in a Russian voice, which Parakeet writes in Cyrillic.
say -v Milena -o cyrillic_drift.wav --data-format=LEI16@16000 "Гит пуш, даш даш форс, пожалуйста"
echo cyrillic_drift Milena
