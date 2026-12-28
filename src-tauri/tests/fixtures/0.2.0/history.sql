-- The history of Keebye 0.2.0 with made-up dictations. The schema is copied from
-- src-tauri/src/db.rs at the tag v0.2.0. The times are relative, because rows
-- older than 30 days are deleted.
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS dictations (
    id            INTEGER PRIMARY KEY,
    created_at    INTEGER NOT NULL,
    text          TEXT NOT NULL,
    engine        TEXT NOT NULL,
    language      TEXT NOT NULL,
    translated    INTEGER NOT NULL DEFAULT 0,
    target_bundle TEXT,
    char_count    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_dictations_created_at
    ON dictations(created_at DESC);
PRAGMA user_version = 1;
INSERT INTO dictations
    (created_at, text, engine, language, translated, target_bundle, char_count)
VALUES
    (unixepoch('now', '-3 days') * 1000, 'Water the plants on Tuesday.', 'parakeet_int8', 'en', 0, 'com.example.editor', 28),
    (unixepoch('now', '-2 days') * 1000, 'Cumpără pâine și lapte.', 'canary', 'ro', 0, NULL, 23),
    (unixepoch('now', '-1 days') * 1000, 'The blue bicycle is in the garage.', 'canary', 'ro', 1, 'com.example.chat', 34);
