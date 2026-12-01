# Cloud transcription

> **Status: in development.** The backend side of this engine is switched off,
> so it is not available yet. This page describes how it is designed to work.

Keebye transcribes on the device by default. The `cloud` speech engine is the
one feature that sends audio off the machine. It is off until the user picks it,
in onboarding's setup step or in Settings → Speech, and it needs Keebye Pro.

## What happens to an utterance

1. The key is released. The recording (16 kHz mono, at most 300 seconds) is
   gain-normalized like any other.
2. It is sent as a WAV over HTTPS to `POST /api/keebye/stt/transcribe` on the
   backend, with the signed-in session's bearer token and, when the user named
   exactly one language in "Languages you speak", that language code.
3. The backend checks the plan, relays the audio to its speech provider, and
   answers `{ "success": true, "data": { "text": "…", "durationMs": 0 } }`.
4. The text goes through the same cleanup and insertion as a local transcript.

Nothing is sent while the key is held: the cloud engine answers once, at
release.

The backend keeps neither the audio nor the text: it records only how long
the clip was, for the monthly allowance. The speech provider processes the
audio under its own terms and retention, so the app must not say the audio is
deleted.

## When the cloud cannot answer

There is no on-device fallback. A user who picks the cloud engine, in
onboarding or in Settings, has chosen not to run a model on the device, so no
model is downloaded or kept for them. When the cloud cannot answer, the
dictation is not typed and the pill says why:

| Answer | Meaning | Pill |
| --- | --- | --- |
| 402 | No active Keebye Pro plan | "Couldn't transcribe: cloud transcription needs Keebye Pro" |
| 429 with code `KEEBYE_CLOUD_STT_LIMIT_EXCEEDED` | Monthly cloud minutes used up | "Couldn't transcribe: your cloud minutes for this month are used up. Pick an on-device engine in Settings to keep dictating" |
| anything else | Offline, timeout, rate limited, service paused or failing | "Couldn't transcribe: the cloud did not answer (…). Check your connection and try again" |

An account that loses Pro with the cloud engine still selected gets the first
message without a request being made. The wait is bounded: 12 seconds plus a
third of the clip's length, at most 75 seconds.

To dictate again the user picks an on-device engine in Settings → Speech and
downloads its model.

## What never goes to the cloud

- AI Factory phone recordings (someone else's audio). They use Parakeet
  Standard on the device whatever the setting, and are refused when that model
  was never downloaded.
- Anything from an account without Pro: no request is made.
- Partial audio while the key is held.

## Code

- `src-tauri/src/stt/cloud.rs`: the HTTP client, WAV encoding, timeout and
  error mapping, with tests against a local mock backend.
- `src-tauri/src/app_state.rs`: `on_device`, `cloud_language` and the cloud
  branch in `AppStt::run`.
- `src/onboarding.ts`: the "On this Mac / In the cloud" choice on the setup
  step.
- `src-tauri/src/entitlements.rs`: the `cloudStt` capability.
- `src-tauri/src/auth.rs`: `AuthState::backend_session`.
