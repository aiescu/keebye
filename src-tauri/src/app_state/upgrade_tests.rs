//! What Keebye 0.2.0 left on a computer, opened by this version.

use super::*;
use crate::entitlements::Capabilities;

const SETTINGS: &str = include_str!("../../tests/fixtures/0.2.0/settings.json");
const HISTORY: &str = include_str!("../../tests/fixtures/0.2.0/history.sql");
const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn new_folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("keebye-upgrade-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn settings_of_0_2_0_stay_and_a_former_canary_choice_dictates_on_free() {
    let dir = new_folder();
    let path = dir.join("settings.json");
    std::fs::write(&path, SETTINGS).unwrap();
    let (saved, problem) = settings::load_at_start_from(&path);
    std::fs::remove_dir_all(&dir).unwrap();

    assert_eq!(problem, None);
    assert!(saved.onboarding_done, "setup does not start again");
    assert_eq!(saved.hotkey, "RightOption");
    assert!(!saved.factory_target, "no second shortcut appears");
    let words = [("key buy", "Keebye"), ("cooper netties", "Kubernetes")];
    let words = words.map(|(from, to)| (from.to_string(), to.to_string()));
    assert_eq!(saved.dictionary, words);
    assert_eq!(
        saved.per_app_enhancement,
        [("com.example.editor".to_string(), false)].into()
    );
    assert!(!saved.restore_clipboard && !saved.auto_gain);
    assert_eq!(
        (saved.insert_mode.as_str(), saved.stt_language.as_str()),
        ("type", "ro")
    );

    let free = Capabilities::default();
    let parakeet = SttEngineKind::Parakeet(Precision::Int8);
    assert_eq!(speech_engine(&saved, free), Ok(parakeet));

    // An edit on Free works, and the choice is still there with Pro.
    let admission = Admission::default();
    admission.release();
    let mut edited = saved.clone();
    edited.dictionary.pop();
    let mut current = saved;
    persist_settings_update(&mut current, &edited, None, free, &admission, |_| Ok(())).unwrap();
    assert_eq!(current, edited);
    let pro = Capabilities::for_status(Some("pro"));
    assert_eq!(speech_engine(&current, pro), Ok(SttEngineKind::Canary));
}

#[test]
fn history_of_0_2_0_opens_with_every_dictation() {
    for encrypted in [true, false] {
        let dir = new_folder();
        let path = dir.join("keebye.db");
        {
            let old = rusqlite::Connection::open(&path).unwrap();
            if encrypted {
                old.pragma_update(None, "key", KEY).unwrap();
            }
            old.execute_batch(HISTORY).unwrap();
        }
        assert_eq!(db::is_locked(&path), encrypted);

        // The second time it is already in the new form.
        for _ in 0..2 {
            let no_new_key = || panic!("the history has a key");
            let db = open_history_at(&path, encrypted, || Ok(Some(KEY.into())), no_new_key)
                .expect("the old history opens");
            let rows = db.list(10, 0).unwrap();
            let rows: Vec<_> = rows
                .iter()
                .map(|row| (&*row.text, &*row.engine, &*row.language, row.translated))
                .collect();
            assert_eq!(
                rows,
                [
                    ("The blue bicycle is in the garage.", "canary", "ro", true),
                    ("Cumpără pâine și lapte.", "canary", "ro", false),
                    ("Water the plants on Tuesday.", "parakeet_int8", "en", false),
                ]
            );
            assert_eq!(db.search("bicycle", 10).unwrap().len(), 1);
            assert_eq!(db.stats(true).unwrap().wpm, None, "no invented speed");
        }
        assert_eq!(db::is_locked(&path), encrypted);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
