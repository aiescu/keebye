//! Persisted user settings.
//!
//! Stored as JSON at `~/Library/Application Support/com.keebye.app/settings.json`
//! (`dirs::config_dir()` resolves the platform base). Loading is infallible: a
//! missing or corrupt file yields [`Settings::default`] so the app always
//! launches (onboarding — Chunk 5 — fixes real gaps like missing model or
//! permissions). Saving creates the parent directory as needed and replaces the
//! file in one step. A file that cannot be read is renamed, never overwritten.

use std::collections::{BTreeSet, HashMap};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use keebye_core::notice::Level;
use serde::{Deserialize, Serialize};

use crate::hotkey_tap::HotKey;
use crate::model_fetch::SttEngineKind;

/// Application-support subdirectory for this product.
const RELEASE_ID: &str = "com.keebye.app";
pub(crate) const PREVIEW_ID: &str = "com.keebye.app.preview";
pub(crate) const PREVIEW: bool = cfg!(feature = "preview-profile");
const APP_DIR: &str = if PREVIEW { PREVIEW_ID } else { RELEASE_ID };

/// Environment variable that gives a debug build its own settings, history
/// and sign-in, so developing does not touch an installed Keebye. Models stay
/// shared: they are large and only read.
pub const DEV_PROFILE_ENV: &str = "KEEBYE_DEV_PROFILE";

/// `base`, or `base.<profile>` when a debug build names a profile made of
/// letters, digits, `-` and `_` (at most 32 of them).
pub(crate) fn profiled(base: &str, profile: Option<&str>, debug_build: bool) -> String {
    match profile {
        Some(p)
            if debug_build
                && !p.is_empty()
                && p.len() <= 32
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
        {
            format!("{base}.{p}")
        }
        _ => base.to_string(),
    }
}

fn profiled_from_env(base: &str) -> String {
    profiled(
        base,
        std::env::var(DEV_PROFILE_ENV).ok().as_deref(),
        cfg!(debug_assertions),
    )
}

/// The folder under the platform config dir holding settings and history.
pub(crate) fn data_dir_name() -> String {
    profiled_from_env(APP_DIR)
}

/// The secret-store service holding the session and the history key.
pub(crate) fn keychain_service() -> String {
    profiled_from_env(APP_DIR)
}
/// Settings file name inside [`APP_DIR`].
const SETTINGS_FILE: &str = "settings.json";

/// Stable persisted custom chord; native key numbers and labels never enter IPC.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CustomHotkey {
    pub code: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}
impl CustomHotkey {
    pub fn chord(&self) -> Result<keebye_core::custom_hotkey::Chord, String> {
        use keebye_core::custom_hotkey::{Chord, KeyCode, Modifiers};
        let chord = Chord {
            code: KeyCode::parse(&self.code)
                .ok_or_else(|| "Choose a letter, digit, F1–F12, or Space".to_string())?,
            modifiers: Modifiers {
                ctrl: self.ctrl,
                alt: self.alt,
                shift: self.shift,
                meta: self.meta,
            },
        };
        chord.validate(hotkey_platform())?;
        Ok(chord)
    }
}
pub fn hotkey_platform() -> keebye_core::custom_hotkey::Platform {
    if cfg!(target_os = "windows") {
        keebye_core::custom_hotkey::Platform::Windows
    } else {
        keebye_core::custom_hotkey::Platform::Mac
    }
}

/// Only an explicit desktop choice can move text into another app. Older
/// profiles always open the task review screen, even with Factory enabled.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FactoryDestination {
    #[default]
    Tasks,
    ChatGpt,
    Claude,
}

/// The other half of the two-language switch. Never stores audio, text,
/// the active application, or a request to change models.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PreviousLanguage {
    pub source: String,
    pub translate: bool,
}

/// User-configurable dictation settings, persisted verbatim as JSON.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Settings {
    /// Push-to-talk hotkey; one of [`ACCEPTED_HOTKEYS`].
    pub hotkey: String,
    #[serde(default)]
    pub custom_hotkey: Option<CustomHotkey>,
    /// STT engine selection (`"auto"` for now — reserved for future engines).
    pub engine: String,
    /// Dictionary substitutions applied to every transcript (from → to).
    pub dictionary: Vec<(String, String)>,
    /// Whole-dictation triggers expanded literally, without polish.
    #[serde(default)]
    pub voice_snippets: Vec<(String, String)>,
    /// Default for the cleanup/enhancement stage when an app has no override.
    pub enhancement_default: bool,
    /// Per-app enhancement overrides, keyed by frontmost bundle id.
    pub per_app_enhancement: HashMap<String, bool>,
    /// Restore the user's prior clipboard after each paste injection.
    pub restore_clipboard: bool,
    /// Whether first-run onboarding has completed.
    pub onboarding_done: bool,
    /// Apply RMS gain normalization to each utterance before STT so quiet /
    /// whispered speech reaches the level the model expects. Default `true`;
    /// turn off to A/B the raw capture level.
    #[serde(default = "default_true")]
    pub auto_gain: bool,
    /// `parakeet_int8` is the default. Each local model has its own directory,
    /// including the separate `canary` and `canary_202612` exports. Saving a
    /// choice never starts a download. See [`migrate_legacy_engine`].
    #[serde(default = "default_stt_engine")]
    pub stt_engine: String,
    /// Final polish stage: `"rule_based"` (default — the zero-dependency
    /// [`keebye_core::cleanup`] pass) or `"local_llm"` (on-device Qwen3-0.6B
    /// via llama.cpp; opt-in, triggers a separate ~484 MB model download).
    #[serde(default = "default_polish_mode")]
    pub polish_mode: String,
    /// Source language for the multilingual Canary engine (BCP-47 code, e.g.
    /// `"en"`, `"ro"`, `"fr"`). Canary requires an explicit source language —
    /// pinning it is what stops the model thrashing between languages. Ignored
    /// by Parakeet (English-tuned) and Native (system locale). Defaults to
    /// `"en"`.
    #[serde(default = "default_stt_language")]
    pub stt_language: String,
    /// Translate dictated speech to English before insertion. Only the Canary
    /// engine honors this (it can transcribe-and-translate in one pass);
    /// ignored by the other engines. Defaults to `false`.
    #[serde(default)]
    pub translate_to_english: bool,
    /// Not written while unset. Such a field belongs in [`OMITTED_KEYS`], or a
    /// save would bring its old value back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_canary_language: Option<PreviousLanguage>,
    /// Save each dictation's text to the local, on-device history DB (so a lost
    /// dictation can be recovered / re-copied). Text only — audio is never
    /// stored — and rows auto-expire after 30 days. Defaults to `true`; turn off
    /// to store nothing. Never records dictations refused in a secure field.
    #[serde(default = "default_true")]
    pub history_enabled: bool,
    /// Encrypt the on-device history DB at rest with SQLCipher, using a random
    /// key held in the OS secret store (macOS Keychain / Windows Credential
    /// Manager — see [`crate::db_key`]). Defaults to `true`. Turning it off
    /// decrypts the DB back to plaintext; changes take effect on the next
    /// launch (the DB is migrated at startup, never while it is open). If the
    /// key can't be stored, history is disabled rather than written in plaintext.
    #[serde(default = "default_true")]
    pub history_encrypted: bool,
    /// How the transcript is inserted: `"paste"` (default — clipboard + Cmd/Ctrl-V,
    /// fast) or `"type"` (synthesized Unicode keystrokes — no clipboard, works in
    /// terminals over SSH/tmux and with non-QWERTY layouts).
    #[serde(default = "default_insert_mode")]
    pub insert_mode: String,
    /// Dictation that fits a terminal: at a shell prompt spoken symbols become
    /// a command ("dash dash force" → `--force`) and file names become real
    /// paths; inside a coding agent file names become `@path` mentions. Only
    /// applies when a terminal app is frontmost (see `terminal`). Default on.
    #[serde(default = "default_true")]
    pub terminal_mode: bool,
    /// Routing for the additional shortcut. This never changes ordinary dictation.
    #[serde(default)]
    pub factory_destination: FactoryDestination,
    /// The most a voice task may do without a second confirmation. By
    /// default, require a second click before allowing local edits.
    #[serde(default = "default_task_autonomy_cap")]
    pub task_autonomy_cap: String,
    /// One-click tasks on the dashboard's Start tab.
    #[serde(default = "default_easy_start_tasks")]
    pub easy_start_tasks: Vec<EasyTask>,
    /// Let local agents put a question to the user and get a dictated answer
    /// (the `ask_user_by_voice` MCP tool). Default off.
    #[serde(default)]
    pub agents_can_ask: bool,
    /// `"hold"` (default): record while the hotkey is held. `"tap"`: one tap
    /// starts, the next tap stops.
    #[serde(default = "default_dictation_mode")]
    pub dictation_mode: String,
    /// Show the words heard so far in the pill while recording. Default on.
    #[serde(default = "default_true")]
    pub live_preview: bool,
    /// Correct names in the transcript against the working folder's project
    /// and git branch. Default on.
    #[serde(default = "default_true")]
    pub recognition_hints: bool,
    /// The second shortcut, for drafts and spoken tasks. Off by default. It
    /// decides only what that key pair does: coding tasks need no switch.
    #[serde(default)]
    pub factory_target: bool,
    /// Modifier that selects Send to Factory; one of
    /// [`ACCEPTED_FACTORY_MODIFIERS`]. Defaults to `"Option"`.
    #[serde(default = "default_factory_modifier")]
    pub factory_modifier: String,
    /// Release the microphone after five minutes without a recording, so
    /// macOS stops showing it as in use; the next recording opens it again
    /// and may lose its first fraction of a second. Off: the microphone stays
    /// warm for the app's lifetime. Default on. Applies without a restart.
    #[serde(default = "default_true")]
    pub mic_idle_release: bool,
    /// Which installed agent runs a task when the speaker names
    /// none: `"auto"` (Claude Code, else Codex), `"claude"` or `"codex"`.
    /// Anything else is treated as `"auto"`. An agent named in the speech
    /// still wins when it is installed. Default `"auto"`.
    #[serde(default = "default_task_agent")]
    pub task_agent: String,
    /// Preselect one review for newly composed tasks. The user can change it
    /// on the review card before starting a task.
    #[serde(default)]
    pub task_review_by_default: bool,
    /// Preselect waiting for the reset at the account's usage limit for newly
    /// composed tasks. The task card remembers its last choice here.
    #[serde(default)]
    pub task_keep_going: bool,
    /// Say out loud, with the system's on-device voice, when a coding
    /// task finishes, needs an answer or fails. Default on. Applies without a
    /// restart.
    #[serde(default = "default_true")]
    pub task_voice_alerts: bool,
    /// Which cards at the bottom of the screen say how the agents stand. Default
    /// `"everything"`. Applies without a restart.
    #[serde(default)]
    pub notices: Level,
    /// A notice comes with the figure or the mark of its agent. Default on.
    #[serde(default = "default_true")]
    pub notice_figures: bool,
    /// A notice shows the agent's question itself. Default off: others may see
    /// the screen.
    #[serde(default)]
    pub notice_question: bool,
    /// A soft tone comes with a notice that needs the person. Default off.
    #[serde(default)]
    pub notice_sound: bool,
    /// A dictation that is only "send", "approve", "deny", "stop" (or a
    /// synonym) into a terminal running a coding agent presses Return or
    /// Escape instead of typing the word; at a shell prompt only the "send"
    /// words press Return. Default off: off, dictation never presses Return.
    #[serde(default)]
    pub voice_commands: bool,
    /// Languages the user speaks, as codes (`"en"`, `"ro"`, …), chosen in
    /// onboarding. Default empty: nothing is known, so no script guard runs
    /// (an install from before onboarding asked must not start rewriting
    /// Cyrillic or Greek output), and cleanup goes by the computer's languages.
    #[serde(default)]
    pub languages: Vec<String>,
    /// What the user dictates for (onboarding answers such as `"coding"`).
    /// Default empty.
    #[serde(default)]
    pub use_cases: Vec<String>,
    /// The onboarding screen to resume at. Default `0`.
    #[serde(default)]
    pub onboarding_step: u32,
}

/// Serde default for [`Settings::auto_gain`] on settings files written before
/// the field existed (a missing field must not reset the whole settings blob).
fn default_true() -> bool {
    true
}

/// Serde default for [`Settings::stt_engine`] on settings files written before
/// the field existed (and the shipped default for a fresh install).
fn default_stt_engine() -> String {
    "parakeet_int8".to_string()
}

/// Serde default for [`Settings::polish_mode`] on older settings files. Keeps
/// the historical rule-based behavior until the user opts into the local LLM.
fn default_polish_mode() -> String {
    "rule_based".to_string()
}

/// Serde default for [`Settings::stt_language`] — the Canary source language.
fn default_stt_language() -> String {
    "en".to_string()
}

/// Serde default for [`Settings::insert_mode`] — clipboard paste.
fn default_insert_mode() -> String {
    "paste".to_string()
}

/// A one-click task on the dashboard: a label, what to ask for, optionally
/// the Factory project it belongs to, and how much the agent may do.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EasyTask {
    pub label: String,
    pub task: String,
    #[serde(default)]
    pub project: Option<String>,
    /// The preset can limit the task to reading or let it edit files.
    pub autonomy: String,
}

/// Serde default for [`Settings::task_autonomy_cap`].
fn default_task_autonomy_cap() -> String {
    "read".to_string()
}

/// Serde default for [`Settings::task_agent`].
fn default_task_agent() -> String {
    "auto".to_string()
}

/// Serde default for [`Settings::dictation_mode`].
fn default_dictation_mode() -> String {
    "hold".to_string()
}

/// Serde default for [`Settings::easy_start_tasks`]: three that fit any
/// repository and change nothing.
fn default_easy_start_tasks() -> Vec<EasyTask> {
    [
        (
            "Review my changes",
            "Review my uncommitted changes and list real problems",
        ),
        (
            "Explain failing tests",
            "Run the tests and explain what fails and why",
        ),
        (
            "Summarise this week",
            "Summarise what changed in this repository this week",
        ),
    ]
    .into_iter()
    .map(|(label, task)| EasyTask {
        label: label.to_string(),
        task: task.to_string(),
        project: None,
        autonomy: "read".to_string(),
    })
    .collect()
}

/// Serde default for [`Settings::factory_modifier`].
fn default_factory_modifier() -> String {
    "Option".to_string()
}

/// The key a new user starts with. Every Mac has a right Command key, but
/// most Windows keyboards have no right Windows key, so Windows starts with
/// Right Ctrl ("Fn" is its saved name).
fn first_hotkey(windows: bool) -> &'static str {
    if windows {
        "Fn"
    } else {
        "RightCmd"
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkey: first_hotkey(cfg!(target_os = "windows")).to_string(),
            custom_hotkey: None,
            engine: "auto".to_string(),
            dictionary: Vec::new(),
            voice_snippets: Vec::new(),
            enhancement_default: true,
            per_app_enhancement: HashMap::new(),
            restore_clipboard: true,
            onboarding_done: false,
            auto_gain: true,
            stt_engine: "parakeet_int8".to_string(),
            polish_mode: "rule_based".to_string(),
            stt_language: "en".to_string(),
            translate_to_english: false,
            previous_canary_language: None,
            history_enabled: true,
            history_encrypted: true,
            insert_mode: "paste".to_string(),
            factory_target: false,
            terminal_mode: true,
            factory_destination: FactoryDestination::Tasks,
            task_autonomy_cap: default_task_autonomy_cap(),
            easy_start_tasks: default_easy_start_tasks(),
            agents_can_ask: false,
            dictation_mode: default_dictation_mode(),
            live_preview: true,
            recognition_hints: true,
            factory_modifier: default_factory_modifier(),
            mic_idle_release: true,
            task_agent: default_task_agent(),
            task_review_by_default: false,
            task_keep_going: false,
            task_voice_alerts: true,
            notices: Level::Everything,
            notice_figures: true,
            notice_question: false,
            notice_sound: false,
            voice_commands: false,
            languages: Vec::new(),
            use_cases: Vec::new(),
            onboarding_step: 0,
        }
    }
}

/// Every push-to-talk hotkey string the app accepts, in picker order.
///
/// Single source of truth for the two places that gate a hotkey choice:
/// [`Settings::hotkey_enum`] (string → tap key) and `app_state::set_settings`
/// (save-time validation). They used to hard-code separate lists, so adding a
/// key to one without the other either rejected the save or silently ran the
/// tap on the default key. Must stay in step with the radio `value`s in
/// `settings.html` / `onboarding.html` and the `Hotkey` union in
/// `src/settings-types.ts`.
pub const PRESET_HOTKEYS: [&str; 5] = ["Fn", "LeftCmd", "RightCmd", "LeftOption", "RightOption"];
pub const ACCEPTED_HOTKEYS: [&str; 6] = [
    "Fn",
    "LeftCmd",
    "RightCmd",
    "LeftOption",
    "RightOption",
    "Custom",
];

/// Every Send to Factory modifier string the app accepts, in picker order.
/// Must stay in step with `keebye_core::gesture::Modifier::parse`, the
/// `FactoryModifier` union in `src/settings-types.ts` and the picker in
/// `settings.html`.
pub const ACCEPTED_FACTORY_MODIFIERS: [&str; 5] =
    ["Option", "Control", "Shift", "RightOption", "RightShift"];

impl Settings {
    /// The modifier that selects Send to Factory, or `None` while it is off
    /// (or the stored string is unknown) — then every press dictates.
    pub fn factory_modifier_enum(&self) -> Option<keebye_core::gesture::Modifier> {
        if !self.factory_target {
            return None;
        }
        keebye_core::gesture::Modifier::parse(&self.factory_modifier)
    }

    /// Legacy profiles sometimes left the translate flag armed for English
    /// or for a different engine. Never carry that into a later language switch.
    fn normalize_stored_speech(&mut self) {
        if let Some(source) = crate::stt::canary::source_language(&self.stt_language) {
            self.stt_language = source.to_string();
        }
        if !SttEngineKind::parse(&self.stt_engine).is_canary() || self.stt_language == "en" {
            self.translate_to_english = false;
        }
    }

    /// Apply a source/engine change and its output language in a single save.
    /// A malformed legacy source never prevents an unrelated preference edit.
    pub(crate) fn prepare_speech_change(&mut self, old: &Self) -> Result<(), String> {
        // The native save path owns this shortcut. Older windows may omit it.
        self.previous_canary_language
            .clone_from(&old.previous_canary_language);
        if self.stt_engine == old.stt_engine
            && self.stt_language == old.stt_language
            && self.translate_to_english == old.translate_to_english
        {
            return Ok(());
        }
        #[cfg(not(target_os = "macos"))]
        if self.stt_engine == "native" && self.stt_engine != old.stt_engine {
            return Err("Choose Parakeet or Canary on Windows.".into());
        }
        let enabling = self.translate_to_english && !old.translate_to_english;
        // Turning translation off asks nothing about the spoken language.
        let disabling = old.translate_to_english
            && !self.translate_to_english
            && self.stt_engine == old.stt_engine
            && self.stt_language == old.stt_language;
        self.normalize_stored_speech();
        if enabling && !self.translate_to_english {
            return Err(
                "Select Canary and a non-English source language before translating.".into(),
            );
        }
        if SttEngineKind::parse(&self.stt_engine).is_canary() {
            if !disabling && crate::stt::canary::source_language(&self.stt_language).is_none() {
                return Err("Choose a supported spoken language for Canary.".into());
            }
            if SttEngineKind::parse(&old.stt_engine).is_canary() {
                if let Some(source) = crate::stt::canary::source_language(&old.stt_language)
                    .filter(|&source| source != self.stt_language)
                {
                    self.previous_canary_language = Some(PreviousLanguage {
                        source: source.into(),
                        translate: old.translate_to_english && source != "en",
                    });
                }
            }
        }
        Ok(())
    }

    pub fn validate_hotkey(&self) -> Result<(), String> {
        if !ACCEPTED_HOTKEYS.contains(&self.hotkey.as_str()) {
            return Err(format!("unknown hotkey: {}", self.hotkey));
        }
        if let Some(custom) = &self.custom_hotkey {
            custom.chord()?;
        }
        if self.hotkey == "Custom" && self.custom_hotkey.is_none() {
            return Err("Record a custom shortcut first".into());
        }
        Ok(())
    }

    /// Map the persisted hotkey string to the tap enum, defaulting to
    /// [`HotKey::RightCmd`] for any value outside [`ACCEPTED_HOTKEYS`].
    pub fn hotkey_enum(&self) -> HotKey {
        match self.hotkey.as_str() {
            "Custom" => self
                .custom_hotkey
                .as_ref()
                .and_then(|c| c.chord().ok())
                .map(HotKey::Custom)
                .unwrap_or(HotKey::RightCmd),
            "Fn" => HotKey::Fn,
            "LeftCmd" => HotKey::LeftCmd,
            "LeftOption" => HotKey::LeftOption,
            "RightOption" => HotKey::RightOption,
            _ => HotKey::RightCmd,
        }
    }
}

/// Absolute path to the settings file, if the platform config dir resolves.
fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|base| base.join(data_dir_name()).join(SETTINGS_FILE))
}

/// This app's own bundle id. A per-app enhancement override keyed on our own
/// bundle is meaningless (you never dictate *into* Keebye) and is almost always
/// the accidental result of the settings window being frontmost when "add
/// current app" was clicked — so it is stripped on load.
pub(crate) const OWN_BUNDLE_ID: &str = APP_DIR;
/// Whether `id` names Keebye itself. macOS reports the app in front by its
/// bundle id, Windows by the file name of its program.
pub(crate) fn is_own_app(id: &str) -> bool {
    id == OWN_BUNDLE_ID
        || std::env::current_exe().is_ok_and(|exe| {
            exe.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(id))
        })
}

/// Superseded bundle ids (product renames). Any per-app override left keyed on
/// one of these is stale and is stripped on load — e.g. `com.hushsay.app` from
/// before the HushSay → Keebye rename.
const LEGACY_BUNDLE_IDS: &[&str] = &["com.hushsay.app"];

/// Remove per-app enhancement overrides keyed on our own or a superseded bundle
/// id. These can never fire usefully at dictation time (the frontmost app is the
/// paste target, never Keebye), so dropping them only cleans up dead entries.
fn strip_self_overrides(settings: &mut Settings) {
    settings.per_app_enhancement.remove(RELEASE_ID);
    settings.per_app_enhancement.remove(PREVIEW_ID);
    settings.per_app_enhancement.retain(|id, _| !is_own_app(id));
    for legacy in LEGACY_BUNDLE_IDS {
        settings.per_app_enhancement.remove(*legacy);
    }
}

/// Legacy JSON key (pre–`stt_engine`) that selected model precision.
const LEGACY_PRECISION_KEY: &str = "stt_precision";
/// Current JSON key selecting the STT engine.
const STT_ENGINE_KEY: &str = "stt_engine";

/// In-place upgrade of an older `settings.json` that carries `stt_precision` but
/// no `stt_engine`: map `int8 → parakeet_int8`, `fp32 → parakeet_fp32`. Only
/// fills `stt_engine` when it is absent, so an explicit new value always wins and
/// the migration never resets a user who has already moved to the new field.
fn migrate_legacy_engine(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if obj.contains_key(STT_ENGINE_KEY) {
        return;
    }
    let engine = match obj.get(LEGACY_PRECISION_KEY).and_then(|v| v.as_str()) {
        Some("fp32") => "parakeet_fp32",
        Some("int8") => "parakeet_int8",
        _ => return,
    };
    obj.insert(
        STT_ENGINE_KEY.to_string(),
        serde_json::Value::String(engine.to_string()),
    );
}

/// Known fields that a save can leave out, unlike those of a newer version.
const OMITTED_KEYS: [&str; 2] = ["previous_canary_language", LEGACY_PRECISION_KEY];

/// Parse settings JSON, falling back to [`Settings::default`] on any error.
fn parse_or_default(bytes: &[u8]) -> Settings {
    parse(bytes).unwrap_or_default()
}

/// Parse settings JSON; `None` when this version cannot read it.
///
/// Runs [`migrate_legacy_engine`] between the JSON parse and the struct
/// deserialize so an older file's `stt_precision` upgrades to `stt_engine`
/// without resetting the rest of the user's settings.
fn parse(bytes: &[u8]) -> Option<Settings> {
    let mut value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    migrate_legacy_engine(&mut value);
    // A malformed added field must not reset a user's unrelated preferences.
    if let Some(object) = value.as_object_mut() {
        if object.get("previous_canary_language").is_some_and(|value| {
            serde_json::from_value::<PreviousLanguage>(value.clone()).map_or(true, |v| {
                crate::stt::canary::source_language(&v.source)
                    .is_none_or(|code| code != v.source || (code == "en" && v.translate))
            })
        }) {
            object.remove("previous_canary_language");
        }
        if object.get("factory_destination").is_some_and(|value| {
            serde_json::from_value::<FactoryDestination>(value.clone()).is_err()
        }) {
            object.remove("factory_destination");
            object.insert("factory_target".into(), serde_json::Value::Bool(false));
        }
        if object
            .get("notices")
            .is_some_and(|value| serde_json::from_value::<Level>(value.clone()).is_err())
        {
            object.remove("notices");
        }
        let invalid = object.get("custom_hotkey").is_some_and(|v| {
            !v.is_null()
                && serde_json::from_value::<CustomHotkey>(v.clone())
                    .ok()
                    .and_then(|c| c.chord().ok())
                    .is_none()
        });
        if invalid {
            object.insert("custom_hotkey".into(), serde_json::Value::Null);
        }
        if object.get("hotkey").and_then(|v| v.as_str()) == Some("Custom")
            && object.get("custom_hotkey").is_none_or(|v| v.is_null())
        {
            object.insert(
                "hotkey".into(),
                serde_json::Value::String("RightCmd".into()),
            );
        }
    }
    let mut settings: Settings = serde_json::from_value(value).ok()?;
    strip_self_overrides(&mut settings);
    settings.normalize_stored_speech();
    // Old profiles could offer publishing. Only local editing survives the
    // migration. Unknown levels never grant permission to modify a file.
    for value in std::iter::once(&mut settings.task_autonomy_cap).chain(
        settings
            .easy_start_tasks
            .iter_mut()
            .map(|task| &mut task.autonomy),
    ) {
        match value.as_str() {
            "read" | "edit" => {}
            "edit_pr" => *value = "edit".into(),
            _ => *value = "read".into(),
        }
    }
    if !matches!(settings.task_agent.as_str(), "auto" | "claude" | "codex") {
        // Do not redirect a saved choice to another provider without review.
        settings.task_agent = default_task_agent();
        if settings.factory_destination == FactoryDestination::Tasks {
            settings.factory_target = false;
        }
    }
    Some(settings)
}

/// Load settings from disk. A missing or corrupt file yields
/// [`Settings::default`]; this function never panics and never errors.
pub fn load() -> Settings {
    settings_path().map_or_else(Settings::default, |path| load_from(&path))
}

fn load_from(path: &Path) -> Settings {
    match std::fs::read(path) {
        Ok(bytes) => parse_or_default(&bytes),
        Err(_) => Settings::default(),
    }
}

/// [`load`] for the start of the app: a file that cannot be read is set aside,
/// and the second value tells the user.
pub fn load_at_start() -> (Settings, Option<String>) {
    settings_path().map_or_else(Default::default, |path| load_at_start_from(&path))
}

/// Settings files that were missing or out of reach at the start. The settings
/// in use do not come from them, so the first save keeps what it finds there.
static NOT_LOADED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

pub(crate) fn load_at_start_from(path: &Path) -> (Settings, Option<String>) {
    let not_loaded = || {
        let mut files = NOT_LOADED.lock().unwrap_or_else(|e| e.into_inner());
        files.insert(path.to_path_buf());
    };
    match patiently(Duration::from_secs(1), || std::fs::read(path)) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            not_loaded();
            return Default::default();
        }
        Err(e) => eprintln!("keebye: could not read the settings file: {e}"),
        Ok(bytes) => {
            if let Some(settings) = parse(&bytes) {
                return (settings, None);
            }
        }
    }
    let kept = match set_aside(path) {
        Ok(kept) => format!(
            " Nothing was deleted: the old file is now {}.",
            kept.display()
        ),
        Err(e) => {
            eprintln!("keebye: could not set the unreadable settings file aside: {e}");
            not_loaded();
            String::new()
        }
    };
    let problem = format!(
        "Keebye could not read your settings, so it is starting with new ones.{kept} \
         Please go through setup again. Dictations are saved in History again; you can \
         turn that off in Settings."
    );
    (Settings::default(), Some(problem))
}

/// Repeat `step` for up to `limit` while another program, such as a virus
/// scanner, holds the file.
fn patiently<T>(
    limit: Duration,
    mut step: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let start = Instant::now();
    loop {
        match step() {
            Err(e) if e.kind() != ErrorKind::NotFound && start.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    patiently(Duration::from_millis(200), || std::fs::rename(from, to))
}

/// Rename a settings file that was not loaded and return its new path. Never
/// replaces a copy kept earlier.
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let mut kept = path.with_extension("json.damaged");
    let mut copy = 2;
    while kept.exists() {
        kept = path.with_extension(format!("json.damaged-{copy}"));
        copy += 1;
    }
    rename(path, &kept)?;
    Ok(kept)
}

/// Persist settings to disk, creating the parent directory if needed.
pub fn save(settings: &Settings) -> anyhow::Result<()> {
    save_to(
        &settings_path().context("resolve platform config directory")?,
        settings,
    )
}

/// Save in one step: after a crash the file holds all of the old settings or
/// all of the new ones. A file that cannot be read is never replaced.
fn save_to(path: &Path, settings: &Settings) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create settings directory {}", parent.display()))?;
    }
    let stored = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("read settings in {}", path.display())),
    };
    let mut not_loaded = NOT_LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let keep = stored
        .as_ref()
        .is_some_and(|bytes| not_loaded.contains(path) || parse(bytes).is_none());
    let mut json = serde_json::to_value(settings).context("serialize settings")?;
    // Keep what a newer version added, for when it is installed again.
    let stored = stored.and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if let (Some(new), Some(serde_json::Value::Object(stored))) = (json.as_object_mut(), stored) {
        for (key, value) in stored {
            if !OMITTED_KEYS.contains(&key.as_str()) {
                new.entry(key).or_insert(value);
            }
        }
    }
    let json = serde_json::to_vec_pretty(&json).context("serialize settings")?;

    // Through a link, as writing in place did.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let tmp = target.with_extension("json.tmp");
    let replace = || {
        let mut file = std::fs::File::create(&tmp)?;
        if let Ok(old) = std::fs::metadata(&target) {
            let _ = file.set_permissions(old.permissions());
        }
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);
        if keep {
            set_aside(&target)?;
        }
        rename(&tmp, &target)
    };
    replace()
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .with_context(|| format!("write settings to {}", path.display()))?;
    not_loaded.remove(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_profile_uses_a_separate_data_directory_and_keychain() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.preview.conf.json")).unwrap();
        assert_eq!(config["identifier"], PREVIEW_ID);
        assert_ne!(RELEASE_ID, PREVIEW_ID);
        let id = if cfg!(feature = "preview-profile") {
            PREVIEW_ID
        } else {
            RELEASE_ID
        };
        assert_eq!(OWN_BUNDLE_ID, id);
        assert_eq!(data_dir_name(), profiled_from_env(id));
        assert_eq!(keychain_service(), profiled_from_env(id));
        assert_eq!(profiled(id, Some("dev"), false), id);
        let default_path =
            crate::ask::discovery_path_from(None, Some(std::path::PathBuf::from("base"))).unwrap();
        assert_eq!(
            default_path,
            std::path::Path::new("base")
                .join(data_dir_name())
                .join("integrations")
                .join("ask.json")
        );
        let status = crate::updater::UpdateDto::default().status;
        assert_eq!(
            status,
            if cfg!(feature = "preview-profile") {
                "preview"
            } else {
                "idle"
            }
        );
    }

    #[test]
    fn a_dev_profile_separates_data_only_in_a_debug_build() {
        assert_eq!(profiled("com.keebye.app", None, true), "com.keebye.app");
        assert_eq!(
            profiled("com.keebye.app", Some("dev"), true),
            "com.keebye.app.dev"
        );
        assert_eq!(
            profiled("com.keebye.app", Some("dev"), false),
            "com.keebye.app"
        );
        for bad in ["", "../x", "a b", "a/b", &"x".repeat(33)] {
            assert_eq!(
                profiled("com.keebye.app", Some(bad), true),
                "com.keebye.app"
            );
        }
    }

    #[test]
    fn keebye_recognizes_itself_by_bundle_id_and_by_program_name() {
        let program = std::env::current_exe().unwrap();
        let program = program.file_name().unwrap().to_str().unwrap();
        for own in [OWN_BUNDLE_ID, program, &program.to_uppercase()] {
            assert!(is_own_app(own), "{own}");
        }
        for other in ["com.apple.TextEdit", "notepad.exe", ""] {
            assert!(!is_own_app(other), "{other}");
        }
        // An override that an earlier build saved for Keebye itself.
        let mut settings = Settings::default();
        for id in [program, "notepad.exe"] {
            settings.per_app_enhancement.insert(id.into(), false);
        }
        strip_self_overrides(&mut settings);
        assert!(settings.per_app_enhancement.keys().eq(["notepad.exe"]));
    }

    fn custom_example() -> CustomHotkey {
        CustomHotkey {
            code: "KeyK".into(),
            ctrl: true,
            shift: true,
            alt: false,
            meta: false,
        }
    }
    fn with_hotkey(hotkey: &str) -> Settings {
        Settings {
            hotkey: hotkey.to_string(),
            custom_hotkey: (hotkey == "Custom").then(custom_example),
            ..Settings::default()
        }
    }

    #[test]
    fn complete_binding_identity_changes_only_for_the_selected_custom_chord() {
        let mut a = with_hotkey("Custom");
        let mut b = a.clone();
        b.custom_hotkey.as_mut().unwrap().code = "KeyJ".into();
        assert_ne!(a.hotkey_enum(), b.hotkey_enum());
        a.hotkey = "RightCmd".into();
        b.hotkey = "RightCmd".into();
        assert_eq!(a.hotkey_enum(), b.hotkey_enum());
        b.custom_hotkey.as_mut().unwrap().code = "Escape".into();
        assert!(b.validate_hotkey().is_err());
        b.custom_hotkey = None;
        assert!(b.validate_hotkey().is_ok());
        b.hotkey = "Custom".into();
        assert!(b.validate_hotkey().is_err());
    }
    #[test]
    fn migrate_old_task_permissions_without_replacing_saved_words() {
        let mut settings = Settings::default();
        assert_eq!(settings.task_autonomy_cap, "read");
        settings.dictionary = vec![("keep eye".to_string(), "Keebye".to_string())];
        settings.task_autonomy_cap = "edit_pr".into();
        settings.easy_start_tasks[0].autonomy = "edit_pr".into();
        settings.easy_start_tasks[1].autonomy = "something new".into();
        let load = |s: &Settings| parse_or_default(&serde_json::to_vec(s).unwrap());
        let next = load(&settings);
        assert_eq!(next.task_autonomy_cap, "edit");
        assert_eq!(next.easy_start_tasks[0].autonomy, "edit");
        assert_eq!(next.easy_start_tasks[1].autonomy, "read");
        assert_eq!(next.dictionary, settings.dictionary);
        assert_eq!(next, load(&next));
        settings.task_autonomy_cap = "unknown".into();
        settings.task_agent = "unavailable".into();
        settings.factory_target = true;
        settings.factory_destination = FactoryDestination::Tasks;
        let next = load(&settings);
        assert_eq!(next.task_autonomy_cap, "read");
        assert_eq!(next.task_agent, "auto");
        assert!(!next.factory_target);
    }

    #[test]
    fn custom_hotkey_roundtrips_and_presets_preserve_saved_chord() {
        let mut settings = with_hotkey("Custom");
        let decoded = parse_or_default(&serde_json::to_vec(&settings).unwrap());
        assert_eq!(decoded, settings);
        assert_eq!(decoded.hotkey_enum().id(), "Custom:Ctrl+Shift+KeyK");
        settings.hotkey = "Fn".into();
        assert!(settings.validate_hotkey().is_ok());
        assert_eq!(settings.hotkey_enum(), HotKey::Fn);
        assert!(settings.custom_hotkey.is_some());
    }
    #[test]
    fn old_or_malformed_custom_field_does_not_reset_other_settings() {
        let mut settings = with_hotkey("Custom");
        settings.history_enabled = false;
        let mut value = serde_json::to_value(&settings).unwrap();
        value["custom_hotkey"] = serde_json::json!({"code":"KeyK"});
        let loaded = parse_or_default(&serde_json::to_vec(&value).unwrap());
        assert_eq!(loaded.hotkey, "RightCmd");
        assert_eq!(loaded.custom_hotkey, None);
        assert!(!loaded.history_enabled);
        value["hotkey"] = serde_json::json!("Fn");
        value.as_object_mut().unwrap().remove("custom_hotkey");
        let loaded = parse_or_default(&serde_json::to_vec(&value).unwrap());
        assert_eq!(loaded.hotkey, "Fn");
        assert!(loaded.custom_hotkey.is_none());
    }
    #[test]
    fn old_settings_without_snippets_preserve_existing_preferences() {
        let mut old = Settings::default();
        old.dictionary.push(("old".into(), "kept".into()));
        old.history_enabled = false;
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().remove("voice_snippets");
        assert_eq!(parse_or_default(json.to_string().as_bytes()), old);
    }

    #[test]
    fn default_serializes_and_deserializes_to_equal_value() {
        let d = Settings::default();
        let json = serde_json::to_vec(&d).expect("serialize default");
        let back: Settings = serde_json::from_slice(&json).expect("deserialize default");
        assert_eq!(d, back);
    }

    #[test]
    fn stored_speech_cannot_rearm_an_old_translation_after_a_switch() {
        for (engine, source, expected, enabled) in [
            ("canary", "rO_RO", "ro", true),
            ("canary", "en-GB", "en", false),
            ("canary_202612", "ro-RO", "ro", true),
            ("canary_202612", "en-US", "en", false),
            ("canary_202612_extra", "ro", "ro", false),
            ("parakeet_int8", "ro-RO", "ro", false),
        ] {
            let profile = Settings {
                stt_engine: engine.into(),
                stt_language: source.into(),
                translate_to_english: true,
                ..Settings::default()
            };
            let restored = parse_or_default(&serde_json::to_vec(&profile).unwrap());
            assert_eq!(restored.stt_engine, engine);
            assert_eq!(restored.stt_language, expected);
            assert_eq!(restored.translate_to_english, enabled);
        }
    }

    #[test]
    fn speech_changes_are_atomic_across_source_engine_and_output() {
        let active = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut december = active.clone();
        december.stt_engine = "canary_202612".into();
        december.prepare_speech_change(&active).unwrap();
        assert!(december.translate_to_english);
        assert_eq!(december.stt_language, "ro");
        let mut bad = december.clone();
        bad.stt_language = "ro--RO".into();
        assert!(bad.prepare_speech_change(&december).is_err());
        let mut next = active.clone();
        next.stt_language = "FR-ca".into();
        next.prepare_speech_change(&active).unwrap();
        assert_eq!(next.stt_language, "fr");
        assert!(next.translate_to_english);
        next.stt_language = "en-GB".into();
        next.prepare_speech_change(&active).unwrap();
        assert!(!next.translate_to_english);
        let mut bad = next.clone();
        bad.translate_to_english = true;
        assert!(bad.prepare_speech_change(&next).is_err());
        let mut leaves = active.clone();
        leaves.stt_engine = "parakeet_int8".into();
        leaves.prepare_speech_change(&active).unwrap();
        assert!(!leaves.translate_to_english);
        assert_eq!(leaves.stt_language, "ro");
        let mut bad = active.clone();
        bad.stt_language = "ro--RO".into();
        assert!(bad.prepare_speech_change(&active).is_err());
        let mut unrelated = bad.clone();
        unrelated.history_enabled = !bad.history_enabled;
        assert!(unrelated.prepare_speech_change(&bad).is_ok());
    }

    #[test]
    fn legacy_factory_and_unknown_routes_never_enable_cross_app_paste() {
        let mut v = serde_json::to_value(Settings::default()).unwrap();
        v["factory_target"] = serde_json::json!(true);
        v["factory_tasks"] = serde_json::json!(false);
        v["history_enabled"] = serde_json::json!(false);
        v.as_object_mut().unwrap().remove("factory_destination");
        let s = parse_or_default(&serde_json::to_vec(&v).unwrap());
        assert_eq!(s.factory_destination, FactoryDestination::Tasks);
        assert!(s.factory_target && !s.history_enabled);
        assert_eq!(
            serde_json::to_value(s).unwrap()["factory_destination"],
            "tasks"
        );
        for dest in ["chatgpt", "claude", "tasks", "unrecognized"] {
            v["factory_destination"] = serde_json::json!(dest);
            let restored = parse_or_default(&serde_json::to_vec(&v).unwrap());
            assert!(!restored.history_enabled);
            if dest == "unrecognized" {
                assert!(!restored.factory_target);
                assert_eq!(restored.factory_destination, FactoryDestination::Tasks);
            } else {
                assert!(restored.factory_target);
                assert_eq!(
                    serde_json::to_value(restored).unwrap()["factory_destination"],
                    dest
                );
            }
        }
    }

    /// The switch used to turn coding tasks on as well. A saved file keeps
    /// what its key pair does; no combination turns the pair on by itself.
    #[test]
    fn a_saved_second_shortcut_keeps_its_state_and_destination() {
        for on in [true, false] {
            for (saved, dest) in [
                ("tasks", FactoryDestination::Tasks),
                ("chatgpt", FactoryDestination::ChatGpt),
                ("claude", FactoryDestination::Claude),
            ] {
                let file = serde_json::json!({
                    "hotkey": "Fn", "engine": "auto", "dictionary": [],
                    "enhancement_default": true, "per_app_enhancement": {},
                    "restore_clipboard": true, "onboarding_done": true,
                    "factory_target": on, "factory_destination": saved,
                    "factory_modifier": "RightOption", "task_agent": "codex",
                });
                let s = parse_or_default(&serde_json::to_vec(&file).unwrap());
                assert_eq!((s.factory_target, s.factory_destination), (on, dest));
                assert_eq!(s.factory_modifier_enum().is_some(), on);
                assert_eq!((s.hotkey.as_str(), s.task_agent.as_str()), ("Fn", "codex"));
            }
        }
    }

    #[test]
    fn older_settings_file_without_factory_fields_keeps_everything_else() {
        let base = r#"{"hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true}"#;
        let s = parse_or_default(base.as_bytes());
        assert!(!s.factory_target, "Send to Factory is off by default");
        assert_eq!(s.factory_modifier, "Option");
        assert_eq!(s.hotkey, "Fn", "the rest of the file survives");
        assert!(s.onboarding_done);
    }

    #[test]
    fn older_settings_file_releases_an_idle_mic_and_picks_the_agent_itself() {
        let base = r#"{"hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true}"#;
        let s = parse_or_default(base.as_bytes());
        assert!(s.mic_idle_release);
        assert_eq!(s.task_agent, "auto");
        assert_eq!(s.hotkey, "Fn");
    }

    #[test]
    fn older_settings_file_speaks_task_alerts_and_presses_no_keys() {
        let base = r#"{"hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true}"#;
        let s = parse_or_default(base.as_bytes());
        assert!(s.task_voice_alerts);
        assert!(!s.task_review_by_default);
        assert!(!s.task_keep_going);
        assert!(!s.voice_commands, "voice commands are opt-in");
        let d = Settings::default();
        assert!(d.task_voice_alerts);
        assert!(!d.voice_commands);
        assert_eq!(s.hotkey, "Fn");
    }

    #[test]
    fn an_older_or_newer_settings_file_shows_every_notice() {
        let base = serde_json::to_value(Settings {
            hotkey: "RightCmd".into(),
            notices: Level::Off,
            ..Settings::default()
        });
        let base = base.unwrap();
        assert_eq!(base["notices"], "off");
        for unknown in [None, Some("loud")] {
            let mut file = base.clone();
            match unknown {
                Some(value) => file["notices"] = value.into(),
                None => drop(file.as_object_mut().unwrap().remove("notices")),
            }
            let s = parse(&serde_json::to_vec(&file).unwrap()).expect("the rest is kept");
            assert_eq!(s.notices, Level::Everything);
            assert_eq!(s.hotkey, "RightCmd");
        }
    }

    #[test]
    fn an_older_settings_file_gets_the_usual_notices() {
        let base = r#"{"hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true}"#;
        let s = parse_or_default(base.as_bytes());
        assert!(s.notice_figures);
        assert!(!s.notice_question);
        assert!(!s.notice_sound);
        assert!(s.onboarding_done, "the rest is kept");
    }

    #[test]
    fn preselecting_a_review_or_keep_going_does_not_change_permissions_or_enable_tasks() {
        let saved = Settings {
            task_review_by_default: true,
            task_keep_going: true,
            ..Default::default()
        };
        let reloaded = parse_or_default(&serde_json::to_vec(&saved).unwrap());
        assert!(reloaded.task_review_by_default && reloaded.task_keep_going);
        assert_eq!(reloaded.task_autonomy_cap, "read");
        assert!(!reloaded.factory_target);
    }

    #[test]
    fn older_settings_file_gets_onboarding_profile_defaults() {
        let base = r#"{"hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true}"#;
        let s = parse_or_default(base.as_bytes());
        assert!(s.languages.is_empty(), "no script guard for old installs");
        assert!(s.use_cases.is_empty());
        assert_eq!(s.onboarding_step, 0);
        assert_eq!(s.hotkey, "Fn", "the rest of the file is kept");
        let d = Settings::default();
        assert!(d.languages.is_empty());
        assert!(d.use_cases.is_empty());
        assert_eq!(d.onboarding_step, 0);
    }

    #[test]
    fn onboarding_profile_fields_roundtrip() {
        let s = Settings {
            languages: vec!["en".into(), "ro".into()],
            use_cases: vec!["coding".into(), "email".into()],
            onboarding_step: 3,
            ..Settings::default()
        };
        let decoded = parse_or_default(&serde_json::to_vec(&s).unwrap());
        assert_eq!(decoded, s);
    }

    #[test]
    fn factory_modifier_only_applies_while_turned_on() {
        use keebye_core::gesture::Modifier;
        let mut s = Settings::default();
        assert_eq!(s.factory_modifier_enum(), None);
        s.factory_target = true;
        assert_eq!(s.factory_modifier_enum(), Some(Modifier::Option));
        s.factory_modifier = "Shift".into();
        assert_eq!(s.factory_modifier_enum(), Some(Modifier::Shift));
        s.factory_modifier = "Hyper".into();
        assert_eq!(s.factory_modifier_enum(), None);
    }

    #[test]
    fn every_accepted_factory_modifier_parses() {
        for m in ACCEPTED_FACTORY_MODIFIERS {
            assert!(
                keebye_core::gesture::Modifier::parse(m).is_some(),
                "{m} is accepted but does not parse"
            );
        }
    }

    /// An empty folder of its own, with the path of a settings file in it.
    fn settings_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("keebye-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(SETTINGS_FILE)
    }

    /// The names of the files next to the settings file, and its own.
    fn files_beside(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn with_a_dictionary(from: &str) -> Settings {
        Settings {
            dictionary: vec![(from.into(), "Keebye".into())],
            onboarding_done: true,
            ..Settings::default()
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_previous_settings_stay_whole_while_new_ones_are_written() {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;
        let path = settings_file("atomic");
        let first = with_a_dictionary("first");
        save_to(&path, &first).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        // Whoever has the old file open, or loses power now, still has all of it.
        let mut previous = std::fs::File::open(&path).unwrap();
        let second = with_a_dictionary("second");
        save_to(&path, &second).unwrap();
        let mut bytes = Vec::new();
        previous.read_to_end(&mut bytes).unwrap();
        assert_eq!(parse_or_default(&bytes), first);

        assert_eq!(load_from(&path), second);
        assert_eq!(files_beside(&path), ["settings.json"]);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // A save that cannot finish, or cannot read what it would replace,
        // changes nothing and says so.
        for (locked, normal) in [(path.parent().unwrap(), 0o700), (path.as_path(), 0o600)] {
            let mode = std::fs::Permissions::from_mode;
            std::fs::set_permissions(locked, mode(normal & 0o100)).unwrap();
            let failed = save_to(&path, &first);
            std::fs::set_permissions(locked, mode(normal)).unwrap();
            assert!(failed.is_err(), "{}", locked.display());
            assert_eq!(files_beside(&path), ["settings.json"]);
            assert_eq!(load_from(&path), second);
        }
    }

    #[cfg(unix)]
    #[test]
    fn saving_follows_a_link_to_the_settings_file() {
        let path = settings_file("link");
        let elsewhere = path.with_file_name("synced.json");
        save_to(&elsewhere, &with_a_dictionary("first")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        let second = with_a_dictionary("second");
        save_to(&path, &second).unwrap();
        assert!(path.is_symlink());
        assert_eq!(load_from(&elsewhere), second);
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_kept_and_reported() {
        let path = settings_file("damaged");
        // Nothing to report on a first launch or with a healthy file.
        assert_eq!(load_at_start_from(&path), (Settings::default(), None));
        let healthy = with_a_dictionary("healthy");
        save_to(&path, &healthy).unwrap();
        assert_eq!(load_at_start_from(&path), (healthy, None));

        // Half written, zeroed and emptied by a power cut, or of another shape.
        let whole = std::fs::read(&path).unwrap();
        let damaged: [&[u8]; 4] = [
            &whole[..whole.len() / 2],
            &[0; 64],
            b"",
            br#"{"hotkey":{"newer":"shape"}}"#,
        ];
        for (index, bytes) in damaged.iter().enumerate() {
            std::fs::write(&path, bytes).unwrap();
            let (settings, problem) = load_at_start_from(&path);
            assert_eq!(settings, Settings::default());
            let kept = path.with_file_name(match index {
                0 => "settings.json.damaged".to_string(),
                n => format!("settings.json.damaged-{}", n + 1),
            });
            let problem = problem.expect("the user must be told");
            assert!(problem.contains(&kept.display().to_string()), "{problem}");
            // Whoever had turned it off has to turn it off again.
            assert!(problem.contains("saved in History"), "{problem}");
            save_to(&path, &settings).unwrap();
            assert_eq!(load_at_start_from(&path), (settings, None));
        }
        // Every copy is still there, byte for byte.
        for (name, bytes) in files_beside(&path)[1..].iter().zip(damaged) {
            assert_eq!(std::fs::read(path.with_file_name(name)).unwrap(), bytes);
        }
        assert_eq!(files_beside(&path).len(), 5);

        // The same when the file may not even be opened.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            let (settings, problem) = load_at_start_from(&path);
            assert_eq!(settings, Settings::default());
            assert!(problem.unwrap().contains("settings.json.damaged-5"));
            assert_eq!(files_beside(&path).len(), 5);
        }
    }

    #[test]
    fn a_file_another_program_holds_is_tried_again_for_a_while() {
        let step = |held: u32, error: ErrorKind| {
            let mut tries = 0;
            patiently(Duration::from_millis(100), || {
                tries += 1;
                match tries > held {
                    true => Ok(tries),
                    false => Err(error.into()),
                }
            })
        };
        assert_eq!(step(2, ErrorKind::PermissionDenied).unwrap(), 3);
        // But not for ever, and not when there is no file.
        assert!(step(u32::MAX, ErrorKind::PermissionDenied).is_err());
        assert!(step(1, ErrorKind::NotFound).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_settings_file_that_is_held_for_a_moment_at_start_is_read_after_all() {
        use std::os::unix::fs::PermissionsExt;
        let path = settings_file("held");
        let healthy = with_a_dictionary("healthy");
        save_to(&path, &healthy).unwrap();
        let access =
            |mode| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        access(0o000);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                access(0o600);
            });
            assert_eq!(load_at_start_from(&path), (healthy, None));
        });
        assert_eq!(files_beside(&path), [SETTINGS_FILE]);
    }

    #[cfg(unix)]
    #[test]
    fn a_settings_file_that_was_out_of_reach_at_start_survives_the_next_save() {
        use std::os::unix::fs::PermissionsExt;
        let path = settings_file("out_of_reach");
        save_to(&path, &with_a_dictionary("healthy")).unwrap();
        let healthy = std::fs::read(&path).unwrap();
        let access = |file, folder| {
            let set = |path, mode| {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
            };
            set(path.parent().unwrap(), 0o700);
            set(&path, file);
            set(path.parent().unwrap(), folder);
        };
        // It can neither be read nor renamed.
        access(0o000, 0o500);
        let (settings, problem) = load_at_start_from(&path);
        assert_eq!(settings, Settings::default());
        assert!(!problem.unwrap().contains("Nothing was deleted"));

        // By the time setup is done, whatever held it has let go.
        access(0o600, 0o700);
        for settings in [settings, with_a_dictionary("new")] {
            save_to(&path, &settings).unwrap();
            assert_eq!(load_from(&path), settings);
            // The first save keeps the old file, and only the first.
            let kept = "settings.json.damaged";
            assert_eq!(files_beside(&path), [SETTINGS_FILE, kept]);
            assert_eq!(std::fs::read(path.with_file_name(kept)).unwrap(), healthy);
        }
    }

    #[test]
    fn a_settings_file_that_appears_after_the_start_survives_the_next_save() {
        // It can be a link to a disk that is connected later.
        let path = settings_file("appears");
        save_to(&path, &with_a_dictionary("healthy")).unwrap();
        let healthy = std::fs::read(&path).unwrap();
        let away = path.with_file_name("away");
        std::fs::rename(&path, &away).unwrap();
        assert_eq!(load_at_start_from(&path), (Settings::default(), None));
        std::fs::rename(&away, &path).unwrap();
        let kept = "settings.json.damaged";
        for settings in [Settings::default(), with_a_dictionary("new")] {
            save_to(&path, &settings).unwrap();
            assert_eq!(load_from(&path), settings);
            assert_eq!(files_beside(&path), [SETTINGS_FILE, kept]);
            assert_eq!(std::fs::read(path.with_file_name(kept)).unwrap(), healthy);
        }
    }

    #[test]
    fn a_save_never_replaces_a_file_it_cannot_read() {
        let path = settings_file("damaged_later");
        std::fs::write(&path, "{ half").unwrap();
        save_to(&path, &Settings::default()).unwrap();
        let kept = path.with_file_name("settings.json.damaged");
        assert_eq!(std::fs::read(kept).unwrap(), b"{ half");
    }

    #[test]
    fn saving_keeps_what_a_newer_version_added() {
        let path = settings_file("newer");
        let mut file = serde_json::to_value(Settings {
            previous_canary_language: Some(PreviousLanguage {
                source: "fr".into(),
                translate: false,
            }),
            ..with_a_dictionary("first")
        })
        .unwrap();
        file["from_a_newer_version"] = serde_json::json!({ "level": 3 });
        file[LEGACY_PRECISION_KEY] = "int8".into();
        std::fs::write(&path, file.to_string()).unwrap();

        let mut settings = load_from(&path);
        settings.previous_canary_language = None;
        settings.live_preview = false;
        save_to(&path, &settings).unwrap();

        assert_eq!(load_from(&path), settings);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["from_a_newer_version"],
            serde_json::json!({ "level": 3 })
        );
        // Fields this version knows are not mistaken for newer ones.
        assert!(saved.get("previous_canary_language").is_none());
        assert!(saved.get(LEGACY_PRECISION_KEY).is_none());
    }

    #[test]
    fn malformed_json_falls_back_to_default() {
        assert_eq!(parse_or_default(b"{ not valid json "), Settings::default());
        assert_eq!(parse_or_default(b""), Settings::default());
        assert_eq!(parse_or_default(b"[]"), Settings::default());
    }

    #[test]
    fn legacy_stt_precision_migrates_to_stt_engine_without_resetting() {
        // All non-defaulted fields must be present for the struct deserialize to
        // succeed (only auto_gain / stt_engine / polish_mode have serde defaults).
        let base = r#""hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"per_app_enhancement":{},"restore_clipboard":true,"onboarding_done":true"#;

        // int8 → parakeet_int8, other settings preserved.
        let s = parse_or_default(format!("{{{base},\"stt_precision\":\"int8\"}}").as_bytes());
        assert_eq!(s.stt_engine, "parakeet_int8");
        assert_eq!(s.hotkey, "Fn");
        assert!(s.onboarding_done);

        // fp32 → parakeet_fp32.
        let s = parse_or_default(format!("{{{base},\"stt_precision\":\"fp32\"}}").as_bytes());
        assert_eq!(s.stt_engine, "parakeet_fp32");

        // An explicit stt_engine wins over a lingering legacy stt_precision.
        let s = parse_or_default(
            format!("{{{base},\"stt_engine\":\"parakeet_fp32\",\"stt_precision\":\"int8\"}}")
                .as_bytes(),
        );
        assert_eq!(s.stt_engine, "parakeet_fp32");

        // Neither field present → shipped default, other settings untouched.
        let s = parse_or_default(format!("{{{base}}}").as_bytes());
        assert_eq!(s.stt_engine, "parakeet_int8");
        assert!(s.onboarding_done);
    }

    #[test]
    fn previous_language_survives_restart_but_never_turns_translation_on_implicitly() {
        let start = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro-RO".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut english = start.clone();
        english.stt_language = "en-GB".into();
        english.prepare_speech_change(&start).unwrap();
        let data = serde_json::to_vec(&english).unwrap();
        let restored = parse_or_default(&data);
        assert_eq!(restored, english);
        let last = restored.previous_canary_language.as_ref().unwrap();
        assert_eq!(last.source, "ro");
        assert!(last.translate);
        assert!(!restored.translate_to_english);
        let mut next = restored.clone();
        next.stt_language = "ro".into();
        next.prepare_speech_change(&restored).unwrap();
        assert!(!next.translate_to_english);
        assert_eq!(next.previous_canary_language.as_ref().unwrap().source, "en");
        let mut toggle = next.clone();
        toggle.translate_to_english = true;
        toggle.previous_canary_language = None;
        toggle.prepare_speech_change(&next).unwrap();
        assert_eq!(
            toggle.previous_canary_language,
            next.previous_canary_language
        );
    }

    #[test]
    fn invalid_previous_language_does_not_reset_other_preferences() {
        for invalid in [
            serde_json::json!(42),
            serde_json::json!({"source":"en","translate":true}),
            serde_json::json!({"source":"invalid","translate":false}),
        ] {
            let profile = Settings {
                history_enabled: false,
                ..Settings::default()
            };
            let mut raw = serde_json::to_value(&profile).unwrap();
            raw["previous_canary_language"] = invalid;
            assert_eq!(
                parse_or_default(&serde_json::to_vec(&raw).unwrap()),
                profile
            );
        }
    }

    #[test]
    fn load_strips_own_and_legacy_per_app_overrides() {
        let base = r#""hotkey":"Fn","engine":"auto","dictionary":[],"enhancement_default":true,"restore_clipboard":true,"onboarding_done":true"#;
        let per_app = r#""per_app_enhancement":{"com.keebye.app":true,"com.hushsay.app":false,"com.apple.dt.Xcode":true}"#;
        let s = parse_or_default(format!("{{{base},{per_app}}}").as_bytes());
        // Own + legacy bundle ids dropped; a real target app survives untouched.
        assert!(!s.per_app_enhancement.contains_key("com.keebye.app"));
        assert!(!s.per_app_enhancement.contains_key("com.hushsay.app"));
        assert_eq!(
            s.per_app_enhancement.get("com.apple.dt.Xcode").copied(),
            Some(true)
        );
    }

    #[test]
    fn hotkey_enum_maps_every_offered_string() {
        assert_eq!(with_hotkey("Fn").hotkey_enum(), HotKey::Fn);
        assert_eq!(with_hotkey("LeftCmd").hotkey_enum(), HotKey::LeftCmd);
        assert_eq!(with_hotkey("RightCmd").hotkey_enum(), HotKey::RightCmd);
        assert_eq!(with_hotkey("LeftOption").hotkey_enum(), HotKey::LeftOption);
        assert_eq!(
            with_hotkey("RightOption").hotkey_enum(),
            HotKey::RightOption
        );
    }

    #[test]
    fn a_new_user_starts_with_a_key_the_keyboard_has() {
        assert_eq!(first_hotkey(false), "RightCmd");
        assert_eq!(first_hotkey(true), "Fn");
        let first = Settings::default();
        assert_eq!(first.hotkey, first_hotkey(cfg!(target_os = "windows")));
        assert!(PRESET_HOTKEYS.contains(&first.hotkey.as_str()));
    }

    #[test]
    fn hotkey_enum_falls_back_to_default_only_for_unknown_strings() {
        // The catch-all must never swallow a real choice: a left-side pick that
        // silently installed the tap on Right-Cmd is exactly the bug this guards.
        assert_eq!(with_hotkey("nonsense").hotkey_enum(), HotKey::RightCmd);
        assert_eq!(with_hotkey("").hotkey_enum(), HotKey::RightCmd);
        assert_eq!(with_hotkey("leftcmd").hotkey_enum(), HotKey::RightCmd);
    }

    /// Every accepted string maps to its own distinct variant. Order-independent
    /// on purpose: `ACCEPTED_HOTKEYS` is in picker order, which is presentation
    /// and may be reshuffled. What must hold is that no two strings collide —
    /// a collision is exactly the old bug, where "LeftCmd" fell through the
    /// catch-all and silently became `RightCmd`.
    #[test]
    fn every_accepted_hotkey_string_maps_to_its_own_variant() {
        let expected: HashMap<&str, HotKey> = HashMap::from([
            ("Custom", HotKey::Custom(custom_example().chord().unwrap())),
            ("Fn", HotKey::Fn),
            ("LeftCmd", HotKey::LeftCmd),
            ("RightCmd", HotKey::RightCmd),
            ("LeftOption", HotKey::LeftOption),
            ("RightOption", HotKey::RightOption),
        ]);
        assert_eq!(
            expected.len(),
            ACCEPTED_HOTKEYS.len(),
            "the expectations table and ACCEPTED_HOTKEYS have drifted apart"
        );
        for s in ACCEPTED_HOTKEYS {
            let got = with_hotkey(s).hotkey_enum();
            let want = expected
                .get(s)
                .unwrap_or_else(|| panic!("{s} is accepted but has no expected variant"));
            assert_eq!(got, *want, "hotkey string {s} maps to the wrong variant");
        }
    }

    /// Both radio groups retain the five presets. Custom uses the separate
    /// Settings recorder, whose save path is covered by frontend tests.
    #[test]
    fn hotkey_pickers_preserve_the_five_presets() {
        // CARGO_MANIFEST_DIR is `src-tauri`; the pages live at the repo root.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("repo root");
        // The onboarding wizard offers the presets as chips from its data
        // module, in its own display order.
        let data = std::fs::read_to_string(root.join("src/onboarding-data.ts"))
            .expect("onboarding-data.ts");
        let block = data
            .split("export const PRESETS")
            .nth(1)
            .and_then(|rest| rest.split("];").next())
            .expect("PRESETS list");
        let mut chips: Vec<&str> = block
            .split("id: \"")
            .skip(1)
            .filter_map(|rest| rest.split_once('"').map(|(id, _)| id))
            .collect();
        chips.sort_unstable();
        let mut expected = PRESET_HOTKEYS.to_vec();
        expected.sort_unstable();
        assert_eq!(
            chips, expected,
            "onboarding PRESETS do not match settings::PRESET_HOTKEYS"
        );
        for page in ["settings.html"] {
            let path = root.join(page);
            let html = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let offered: Vec<&str> = html
                .split("name=\"hotkey\"")
                .skip(1)
                .filter_map(|rest| {
                    let v = rest.split_once("value=\"")?.1;
                    v.split_once('"').map(|(value, _)| value)
                })
                .collect();
            assert_eq!(
                offered,
                PRESET_HOTKEYS.as_slice(),
                "{page} radio values do not match settings::PRESET_HOTKEYS"
            );
        }
    }
}
