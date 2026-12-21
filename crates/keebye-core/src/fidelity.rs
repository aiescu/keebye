//! Fidelity guard for the LLM polish stage.
//!
//! A small local model can hallucinate: instead of cleaning up the spoken text
//! it may regurgitate its own prompt's example, paraphrase into unrelated
//! wording, or fall into a repetition loop. Those outputs are worse than doing
//! nothing — they silently replace what the user actually said.
//!
//! [`passes`] is a pure check that decides whether an LLM
//! output is a *plausible cleaned-up version* of the input. The caller uses it
//! as a safety net: if the polished text does not pass, it is discarded and the
//! deterministic rule-based cleanup is used instead. These checks catch
//! common failures but cannot prove two sentences mean the same thing.
//!
//! The overlap checks use lowercased word tokens across scripts. Extra
//! safeguards recognize common English and Romanian negations.

use std::collections::HashMap;

/// Minimum fraction of the input's spoken words that must survive into the
/// output. A faithful cleanup keeps most words (it only trims fillers and fixes
/// punctuation); regurgitation/paraphrase shares almost none of them.
const MIN_INPUT_RETAINED: f64 = 0.5;
/// Ceiling on how much longer the output may be than the input, as a multiple
/// of the input word count. Polish trims or lightly edits — it never doubles
/// the length. Catches a short input expanded into a long invented sentence.
const MAX_EXPANSION: f64 = 2.0;
/// Additive slack on the expansion ceiling so very short faithful inputs
/// ("hello" -> "Hello.") are not rejected by the multiplicative bound alone.
const SLACK: usize = 4;
/// A run repeated at least this many times is treated as a repetition loop
/// (applies to both repeated sentences and repeated token 4-grams).
const REPEAT_LIMIT: usize = 3;
/// Token n-gram width used by the repetition guard.
const NGRAM: usize = 4;
/// Invented-words guard: a cleanup may add at most `1 + input_words / 6` words
/// the speaker did not say (contractions expanded, a typo fixed). An answer to
/// a dictated question ("what's the capital of france" -> "The capital of
/// France is Paris.") keeps most input words, so the overlap guard alone lets
/// it through; the words it adds ("is", "paris") are what give it away.
const NOVEL_BASE: usize = 1;
const NOVEL_PER_INPUT_WORDS: usize = 6;
/// Dropped-content guard: apart from fillers and stutters, a cleanup may drop
/// at most `6 + words / 10` spoken words (a self-correction, "slash", "dot").
/// The 50% overlap floor alone let Qwen3-1.7B silently drop a whole clause of
/// a 70-word dictation.
const DROP_BASE: usize = 6;
const DROP_PER_INPUT_WORDS: usize = 10;

/// Returns true when `output` is a plausible cleaned-up version of `input`
/// (retains most of the spoken words, no runaway expansion or repetition).
/// Used to reject LLM hallucination/regurgitation and fall back to rule-based.
pub fn passes(input: &str, output: &str) -> bool {
    if output.trim().is_empty() {
        return false;
    }

    let in_tokens = tokenize(input);
    let out_tokens = tokenize(output);

    // Nothing was spoken to support an invented answer.
    if in_tokens.is_empty() {
        return out_tokens.is_empty();
    }

    // Two actions can start with the same words but refer to different
    // objects. Preserve word order across the whole negative instruction,
    // allowing punctuation, contractions and deterministic filler removal.
    let content = tokenize(&crate::cleanup::strip_fillers(input));
    if (has_negation(&content) || has_negation(&out_tokens))
        && content != tokenize(&crate::cleanup::strip_fillers(output))
    {
        return false;
    }

    if !directions(&content).eq(directions(&out_tokens)) || !preserves_literals(input, output) {
        return false;
    }

    // Overlap guard: at least MIN_INPUT_RETAINED of the input's word
    // occurrences must be matchable against the output's token multiset.
    if input_overlap(&in_tokens, &out_tokens) < MIN_INPUT_RETAINED {
        return false;
    }

    // Dropped-content guard, on the input without its fillers and stutters.
    let retained = input_overlap(&content, &out_tokens) * content.len() as f64;
    let dropped = content.len() - retained.round() as usize;
    if dropped > DROP_BASE + content.len() / DROP_PER_INPUT_WORDS {
        return false;
    }

    // Expansion guard: the output must not balloon past the input length.
    let max_out = (in_tokens.len() as f64 * MAX_EXPANSION) as usize + SLACK;
    if out_tokens.len() > max_out {
        return false;
    }

    // Repetition guard: reject an immediately-looping output.
    if has_repetition(output, &out_tokens) {
        return false;
    }

    // Invented-words guard: reject an answer or added content.
    if novel_words(&in_tokens, &out_tokens) > NOVEL_BASE + in_tokens.len() / NOVEL_PER_INPUT_WORDS {
        return false;
    }

    true
}

fn has_negation(tokens: &[String]) -> bool {
    tokens.iter().enumerate().any(|(i, word)| {
        // "Thursday, no wait, Friday" is a correction cue in the prompt.
        if word == "no" && i > 0 && i + 2 < tokens.len() && tokens[i + 1] == "wait" {
            return false;
        }
        matches!(
            word.as_str(),
            "no" | "not" | "never" | "without" | "nu" | "fără" | "niciodată"
        ) || word
            .strip_prefix("nu")
            .is_some_and(|s| s.starts_with(['-', '‐', '‑']))
    })
}

// Keep the order of changes, including "a 5% decrease". Limit the window
// and require an adjacent value, a unit or a quantity cue so "raise a ticket
// about task 17" and "clean up the files" are still ordinary prose.
fn directions(tokens: &[String]) -> impl Iterator<Item = bool> + '_ {
    let amount = |w: &str| numeric(w) || crate::devtext::number(w).is_some();
    tokens.iter().enumerate().filter_map(move |(i, word)| {
        let rising = match word.as_str() {
            "increase" | "increases" | "increased" | "increasing" | "raise" | "raises"
            | "raised" | "raising" | "higher" | "rise" | "rose" | "grow" | "grew" | "up"
            | "more" | "above" | "boost" | "crește" | "creste" | "creștem" | "creștere"
            | "crescut" | "mărește" | "mareste" | "majorează" | "majoreaza" | "ridică"
            | "peste" => true,
            "decrease" | "decreases" | "decreased" | "decreasing" | "reduce" | "reduced"
            | "reducing" | "lower" | "lowers" | "lowered" | "lowering" | "drop" | "dropped"
            | "fall" | "fell" | "down" | "less" | "below" | "scade" | "scădem" | "scădere"
            | "scadere" | "scăzut" | "micșorează" | "micsoreaza" | "redu" | "reduceți"
            | "diminuează" | "coboară" | "sub" => false,
            _ => return None,
        };
        let before = tokens[..i].iter().rev().take(2).any(|w| amount(w));
        let rest = &tokens[i + 1..];
        let after = rest.iter().take(7).enumerate().any(|(n, w)| {
            amount(w)
                && (n == 0
                    || matches!(
                        rest[n - 1].as_str(),
                        "by" | "to" | "from" | "cu" | "la" | "de"
                    )
                    || rest.get(n + 1).is_some_and(|s| unit(s).is_some()))
        });
        (before || after).then_some(rising)
    })
}

fn is_flag(word: &str) -> bool {
    word.strip_prefix("--")
        .or_else(|| word.strip_prefix('-'))
        .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphabetic()))
}

fn literal(word: &str) -> &str {
    word.trim_start_matches(['"', '\'', '“', '„', '«', '('])
        .trim_end_matches(['"', '\'', '”', '»', ')', '.', ',', ':', ';', '!', '?'])
}

// Compare the original spellings before tokenization can strip a minus
// sign or @, or lowercase a case-sensitive path. Use a single forward
// scan so swapped ports and missing duplicate digits are rejected too.
fn preserves_literals(input: &str, output: &str) -> bool {
    // Inside quotes even a filler, a repeated word or a single letter can
    // be the point of the dictation. Consume each occurrence just once.
    let mut remaining = output;
    for quoted in crate::cleanup::quoted_literals(input) {
        let Some((_, rest)) = remaining.split_once(quoted) else {
            return false;
        };
        remaining = rest;
    }

    let spoken = measurements(input.split_whitespace().map(literal));
    let mut required = spoken
        .iter()
        .copied()
        .filter(|word| {
            word.contains(char::is_numeric)
                || is_flag(word)
                || crate::cleanup::looks_like_identifier(word)
        })
        .peekable();
    let mut rendered = Vec::new();
    let multiline = output.contains('\n');
    let mut list_index = 1;
    for line in output.lines() {
        for (i, raw) in line.split_whitespace().enumerate() {
            let word = literal(raw);
            if required.peek() == Some(&split_measure(word).0) {
                required.next();
            } else if is_flag(word) {
                // Flag names are case-sensitive. Even an added one may change
                // what a pasted command does.
                return false;
            } else if multiline
                && i == 0
                && raw
                    .strip_suffix(['.', ')'])
                    .and_then(|n| n.parse::<usize>().ok())
                    == Some(list_index)
            {
                // Sequential list markers are formatting, not new quantities.
                list_index += 1;
                continue;
            }
            rendered.push(word);
        }
    }
    required.next().is_none()
        && quantities(spoken.iter().copied())
            == quantities(measurements(rendered.iter().copied()).into_iter())
}

/// Output words the speaker did not say. A word counts as said when every
/// alphanumeric piece of it was spoken ("src/config.rs" from "src slash config
/// dot rs", "parse_config" from "parse config"); digits never count, since
/// spoken numbers are written as figures ("five thirty" -> "5:30").
fn novel_words(in_tokens: &[String], out_tokens: &[String]) -> usize {
    let spoken: std::collections::HashSet<&str> = in_tokens
        .iter()
        .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()))
        .filter(|p| !p.is_empty())
        .collect();
    out_tokens
        .iter()
        .filter(|t| {
            t.split(|c: char| !c.is_alphanumeric())
                .filter(|p| !p.is_empty())
                .any(|p| !spoken.contains(p) && !p.chars().all(|c| c.is_numeric()))
        })
        .count()
}

/// Fraction of input token occurrences that can be matched (consuming) against
/// the output token multiset. Duplicates in the input are matched only as many
/// times as they appear in the output, so a collapsed stutter ("the the" ->
/// "the") only costs the surplus copy.
fn input_overlap(in_tokens: &[String], out_tokens: &[String]) -> f64 {
    let mut available: HashMap<&str, usize> = HashMap::new();
    for t in out_tokens {
        *available.entry(t.as_str()).or_insert(0) += 1;
        // A joined word also accounts for its spoken parts: "parse_config"
        // for "parse config", "src/config.rs" for "src slash config dot rs".
        let pieces: Vec<&str> = t
            .split(|c: char| !c.is_alphanumeric())
            .filter(|p| !p.is_empty())
            .collect();
        if pieces.len() > 1 {
            for p in pieces {
                *available.entry(p).or_insert(0) += 1;
            }
        }
    }
    // Spoken numbers become figures ("three hundred" -> "300").
    let has_figures = out_tokens
        .iter()
        .any(|t| t.chars().any(|c| c.is_ascii_digit()));
    let mut matched = 0usize;
    for t in in_tokens {
        if let Some(count) = available.get_mut(t.as_str()) {
            if *count > 0 {
                *count -= 1;
                matched += 1;
                continue;
            }
        }
        if has_figures
            && (crate::devtext::number(t).is_some()
                || scale(t).is_some()
                || matches!(t.as_str(), "dollars" | "dollar" | "percent"))
        {
            matched += 1;
        }
    }
    matched as f64 / in_tokens.len() as f64
}

fn scale(word: &str) -> Option<u64> {
    match word {
        "hundred" | "sută" | "sute" => Some(100),
        "thousand" | "mie" | "mii" => Some(1_000),
        "million" | "milion" | "milioane" => Some(1_000_000),
        "billion" | "miliard" | "miliarde" => Some(1_000_000_000),
        _ => None,
    }
}

// Canonical spellings are for comparison only. Keep bits distinct from
// bytes, decimal from binary prefixes, and rates from standalone amounts.
fn unit(word: &str) -> Option<&'static str> {
    // Long names may be capitalized. Preserve the case of short symbols.
    let lower;
    let word = if word.len() > 3 && word.starts_with(char::is_uppercase) {
        lower = word.to_lowercase();
        lower.as_str()
    } else {
        word
    };
    Some(match word {
        "B" | "byte" | "bytes" | "octet" | "octeți" => "byte",
        "b" | "bit" | "bits" | "biți" => "bit",
        "KB" | "kB" | "kilobyte" | "kilobytes" => "kilobyte",
        "Kb" | "kb" | "kilobit" | "kilobits" => "kilobit",
        "MB" | "megabyte" | "megabytes" => "megabyte",
        "Mb" | "mb" | "megabit" | "megabits" => "megabit",
        "GB" | "gigabyte" | "gigabytes" => "gigabyte",
        "Gb" | "gb" | "gigabit" | "gigabits" => "gigabit",
        "TB" | "terabyte" | "terabytes" => "terabyte",
        "KiB" | "kibibyte" | "kibibytes" => "kibibyte",
        "MiB" | "mebibyte" | "mebibytes" => "mebibyte",
        "GiB" | "gibibyte" | "gibibytes" => "gibibyte",
        "TiB" | "tebibyte" | "tebibytes" => "tebibyte",
        "Hz" | "hz" | "hertz" => "hz",
        "kHz" | "KHz" | "khz" | "kilohertz" => "khz",
        "MHz" | "mhz" | "megahertz" => "megahertz",
        "mHz" | "millihertz" => "millihertz",
        "GHz" | "ghz" | "gigahertz" => "ghz",
        "ns" | "nanosecond" | "nanoseconds" | "nanosecunde" => "ns",
        "us" | "μs" | "µs" | "microsecond" | "microseconds" | "microsecunde" => "µs",
        "ms" | "msec" | "msecs" | "milliseconds" | "millisecond" | "milisecundă"
        | "milisecunde" => "ms",
        "s" | "sec" | "secs" | "second" | "seconds" | "secundă" | "secunda" | "secunde" => "s",
        "min" | "mins" | "minute" | "minutes" | "minut" => "min",
        "h" | "hr" | "hrs" | "hour" | "hours" | "oră" | "ora" | "ore" => "h",
        "day" | "days" | "zi" | "zile" => "day",
        "week" | "weeks" | "săptămână" | "săptămâni" => "week",
        "month" | "months" | "lună" | "luni" => "month",
        "year" | "years" | "an" | "ani" => "year",
        "%" | "percent" | "procent" | "procente" => "percent",
        "req" | "request" | "requests" | "cerere" | "cereri" => "request",
        "frame" | "frames" | "cadre" => "frame",
        "word" | "words" | "cuvinte" => "word",
        "m" | "meter" | "meters" | "metri" => "m",
        "km" | "kilometer" | "kilometers" | "kilometri" => "km",
        _ => return None,
    })
}

fn rate(word: &str) -> Option<(&'static str, Option<&'static str>)> {
    let (amount, interval) = match word {
        "rps" | "RPS" => ("request", "s"),
        "fps" | "FPS" => ("frame", "s"),
        "wpm" | "WPM" => ("word", "min"),
        _ if word.ends_with("bps") || word.ends_with("Bps") => (&word[..word.len() - 2], "s"),
        _ => match word.split_once('/') {
            Some(parts) => parts,
            None => return Some((unit(word)?, None)),
        },
    };
    Some((unit(amount)?, Some(unit(interval)?)))
}

fn numeric(word: &str) -> bool {
    word.ends_with(|c: char| c.is_ascii_digit())
        && word
            .trim_start_matches(['-', '+', '−'])
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
}

// Only separate a recognized suffix on a numeric literal. Identifiers, flags
// and paths containing digits still require an exact match.
fn split_measure(word: &str) -> (&str, &str) {
    let number = word.trim_end_matches(|c: char| c.is_alphabetic() || matches!(c, '%' | '/'));
    let suffix = &word[number.len()..];
    if !suffix.is_empty() && numeric(number) && rate(suffix).is_some() {
        (number, suffix)
    } else {
        (word, "")
    }
}

// Look ahead at most four words after an amount. Aliases never rewrite the
// text being pasted, only the validation tokens.
fn measurements<'a>(mut words: impl Iterator<Item = &'a str> + Clone) -> Vec<&'a str> {
    let mut result = Vec::new();
    while let Some(raw) = words.next() {
        let (amount, suffix) = split_measure(raw);
        result.push(amount);
        let mut rest = words.clone();
        let candidate = if suffix.is_empty() {
            match rest.next() {
                Some("de") => rest.next().unwrap_or_default(),
                Some("la") if matches!(rest.next(), Some("sută" | "suta")) => "percent",
                Some("per") if rest.next() == Some("cent") => "percent",
                Some(next) => next,
                None => continue,
            }
        } else {
            suffix
        };
        let Some((name, mut interval)) = rate(candidate) else {
            continue;
        };
        // Restrict Romanian number words to actual measurements: "opt"
        // and "nouă" also occur in ordinary non-numeric prose.
        let lower = amount.to_lowercase();
        let normalized = match lower.as_str() {
            "o" | "un" | "unu" | "una" => "one",
            "doi" | "două" | "doua" => "two",
            "trei" => "three",
            "patru" => "four",
            "cinci" => "five",
            "șase" | "sase" => "six",
            "șapte" | "sapte" => "seven",
            "opt" => "eight",
            "nouă" | "noua" => "nine",
            "zece" => "ten",
            _ if numeric(amount)
                || crate::devtext::number(&lower).is_some()
                || scale(&lower).is_some() =>
            {
                amount
            }
            _ => continue,
        };
        *result.last_mut().unwrap() = normalized;
        words = rest.clone();
        if interval.is_none() && matches!(rest.next(), Some("per" | "pe" | "/")) {
            interval = rest.next().and_then(unit);
            if interval.is_some() {
                words = rest;
            }
        }
        result.push(name);
        if let Some(interval) = interval {
            result.extend(["per", interval]);
        }
    }
    result
}

// Compare quantities in order, even when the model renders a spoken number
// as figures. Recognize conservative, common forms from the cleanup prompt.
// Ambiguous conversions can fall back to the original words.
fn quantities<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut words = words.map(str::to_lowercase).peekable();
    let mut result = Vec::new();
    while let Some(mut word) = words.next() {
        let sign = match word.as_str() {
            "minus" | "negative" | "-" | "−" => "-",
            "plus" | "positive" | "+" => "+",
            _ => "",
        };
        if !sign.is_empty() {
            let Some(number) = words
                .next_if(|w| w.contains(char::is_numeric) || crate::devtext::number(w).is_some())
            else {
                // Keep spoken signs with an unparsed amount, but a dash
                // introducing a list item need not denote a negative value.
                if word.starts_with(char::is_alphabetic) {
                    result.push(word);
                }
                continue;
            };
            word = number;
        }
        let next = words.peek().map(String::as_str).unwrap_or_default();
        let mut value = if word.contains(char::is_numeric) {
            word
        } else if let Some(n) = crate::devtext::number(&word) {
            match crate::devtext::number(next) {
                Some(ones @ 1..=9) if n >= 20 && n % 10 == 0 => {
                    words.next();
                    (n + ones).to_string()
                }
                Some(minutes @ 10..=59) if (1..=12).contains(&n) => {
                    words.next();
                    format!("{n}:{minutes}")
                }
                _ => n.to_string(),
            }
        } else {
            if scale(&word).is_some() {
                result.push(word);
            }
            continue;
        };
        // Apply scales to both figures and spoken numbers. Keep the
        // multiplier explicit for zero, decimals, currency or overflow.
        while let Some(multiplier) = words.peek().and_then(|w| scale(w)) {
            words.next();
            if let Some(total) = value
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(multiplier))
                .filter(|n| *n != 0)
            {
                value = total.to_string();
            } else {
                value.push('×');
                value.push_str(&multiplier.to_string());
            }
        }
        match words.peek().map(String::as_str) {
            Some("dollar" | "dollars") => {
                words.next();
                value.insert(0, '$');
            }
            Some("percent") => {
                words.next();
                value.push('%');
            }
            Some("am" | "a.m" | "dimineața") => {
                words.next();
                value.push_str("am");
            }
            Some("pm" | "p.m" | "seara") => {
                words.next();
                value.push_str("pm");
            }
            Some(s) if unit(s) == Some(s) => {
                value.push(' ');
                value.push_str(s);
                words.next();
            }
            _ => {}
        }
        while words.next_if(|w| w == "per").is_some() {
            value.push('/');
            if let Some(interval) = words.next_if(|w| unit(w).is_some()) {
                value.push_str(&interval);
            }
        }
        value.insert_str(0, sign);
        result.push(value);
    }
    result
}

/// Whether the output loops: the same normalized sentence/clause repeated
/// `REPEAT_LIMIT`+ times, OR any token 4-gram occurring `REPEAT_LIMIT`+ times.
fn has_repetition(output: &str, out_tokens: &[String]) -> bool {
    // Sentence-level repetition (split on terminal punctuation, ASCII + common
    // unicode variants), normalized to lowercased whitespace-collapsed form.
    let mut sentences: HashMap<String, usize> = HashMap::new();
    for chunk in output.split(['.', '!', '?', '。', '！', '？', '\n']) {
        let norm = chunk.split_whitespace().collect::<Vec<_>>().join(" ");
        let norm = norm.to_lowercase();
        if norm.is_empty() {
            continue;
        }
        let n = sentences.entry(norm).or_insert(0);
        *n += 1;
        if *n >= REPEAT_LIMIT {
            return true;
        }
    }

    // Token 4-gram repetition.
    if out_tokens.len() >= NGRAM {
        let mut grams: HashMap<&[String], usize> = HashMap::new();
        for window in out_tokens.windows(NGRAM) {
            let n = grams.entry(window).or_insert(0);
            *n += 1;
            if *n >= REPEAT_LIMIT {
                return true;
            }
        }
    }

    false
}

/// Split into lowercased word tokens: whitespace-separated, with surrounding
/// (leading/trailing) punctuation stripped and internal characters kept.
/// Unicode letters and digits are preserved, so non-Latin scripts tokenize the
/// same way as Latin ones.
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for token in measurements(text.split_whitespace().map(literal)) {
        let word = token
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        if word.is_empty() {
            continue;
        }
        // Normalize contractions before both order and overlap checks, so
        // even short instructions ("don't ship") can be written either way.
        if let Some(aux) = word
            .strip_suffix("n't")
            .or_else(|| word.strip_suffix("n’t"))
        {
            let aux = match aux {
                "ca" => "can",
                "wo" => "will",
                "sha" => "shall",
                other => other,
            };
            tokens.push(aux.to_owned());
            tokens.push("not".into());
        } else if word == "cannot" {
            tokens.push("can".into());
            tokens.push("not".into());
        } else if let Some(aux) = word
            .strip_prefix('n')
            .and_then(|s| s.strip_prefix(['-', '‐', '‑']))
            .filter(|s| matches!(*s, "am" | "ai" | "a" | "ați" | "au" | "are" | "aș" | "ar"))
        {
            // Romanian "n-am" = "nu am". Don't classify "n-gram" as negative.
            tokens.push("nu".into());
            tokens.push(aux.to_owned());
        } else {
            tokens.push(word);
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faithful_cleanup_passes() {
        assert!(passes(
            "um so the the test starts now",
            "So the test starts now."
        ));
    }

    #[test]
    fn regurgitation_fails() {
        assert!(!passes(
            "hello whats up",
            "I want to refactor the login handler and return a result instead of crashing."
        ));
    }

    #[test]
    fn repetition_fails() {
        assert!(!passes(
            "hello",
            "I want to refactor the login handler. I want to refactor the login handler. \
             I want to refactor the login handler."
        ));
    }

    #[test]
    fn tiny_faithful_passes() {
        assert!(passes("hello", "Hello."));
    }

    #[test]
    fn empty_output_fails() {
        assert!(!passes("hello", "   "));
    }

    #[test]
    fn multilingual_faithful_passes() {
        assert!(passes("bună dimineața soare", "Bună dimineața, soare."));
    }

    #[test]
    fn refuses_model_edits_that_reverse_instructions() {
        for (spoken, edited) in [
            ("do not edit any files yet", "Edit any files yet."),
            ("don’t delete the local branch", "Delete the local branch."),
            (
                "please publish the change",
                "Please don't publish the change.",
            ),
            ("never commit the draft", "Commit the draft."),
            ("make no changes to the code", "Make changes to the code."),
            ("nu modifica fișierele acum", "Modifică fișierele acum."),
            (
                "trimite raportul fără date personale",
                "Trimite raportul cu date personale.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        assert!(passes(
            "do not change these files yet",
            "Don't change these files yet."
        ));
        assert!(passes(
            "nu modifica fișierele acum",
            "Nu modifica fișierele acum."
        ));
    }

    #[test]
    fn keeps_negation_attached_to_the_original_instruction() {
        for (spoken, edited) in [
            (
                "please do not publish the notes, save the draft",
                "Please publish the notes. Do not save the draft.",
            ),
            (
                "don't send Alice the link, send Bob the link",
                "Send Alice the link. Don't send Bob the link.",
            ),
            (
                "nu trimite mesajul, salvează schița",
                "Trimite mesajul. Nu salva schița.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        assert!(passes(
            "do not, uh, change these files",
            "Don’t change these files."
        ));
        assert!(passes(
            "send it by Thursday no wait Friday",
            "Send it by Friday."
        ));
    }

    #[test]
    fn protects_command_flags_in_both_directions() {
        for (spoken, edited) in [
            ("use ssh -p for the port", "Use ssh -P for the port."),
            ("please run ls -a", "Please run ls."),
            (
                "please run the build again",
                "Please run the build again --force.",
            ),
            ("please use the flag p", "Please use the flag -p."),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        assert!(passes("run ls -la", "Run ls -la."));
        assert!(passes("build and test", "- Build and test."));
    }

    #[test]
    fn punctuation_alone_does_not_authorize_an_invented_sentence() {
        assert!(!passes("...", "I can help with that."));
    }

    #[test]
    fn refuses_changed_or_invented_literal_values() {
        for (spoken, edited) in [
            ("set the timeout to 500 ms", "Set the timeout to 50 ms."),
            ("the delta was -5", "The delta was 5."),
            ("the price is $19.99", "The price is $199.99."),
            (
                "move from port 3000 to 8080",
                "Move from port 8080 to 3000.",
            ),
            ("send the job ID", "Send the job ID 42."),
            (
                "please look at @src/config.ts",
                "Please look at @Src/config.ts.",
            ),
            (
                "please look at @src/config.ts",
                "Please look at src/config.ts.",
            ),
            (
                "rename getUserID in this method",
                "Rename getUserId in this method.",
            ),
            ("check the --dry-run flag", "Check the dry-run flag."),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
    }

    #[test]
    fn spoken_quantities_are_not_a_blank_check_for_figures() {
        for (spoken, edited) in [
            ("please send one copy", "Please send 10 copies."),
            ("the rate is 5", "The rate is 5 percent."),
            (
                "send one copy to the team",
                "Send one copy to the team at 9.",
            ),
            ("we agreed on three hundred dollars", "We agreed on $30."),
            (
                "retry three times on port 5000",
                "Retry 5000 times on port 3.",
            ),
            (
                "the switch is set to five percent",
                "The switch is set to 5.",
            ),
            (
                "please use twenty five credits",
                "Please use 25 credits and 25.",
            ),
            (
                "the meeting is at five thirty pm",
                "The meeting is at 6:30 PM.",
            ),
            ("do this in two steps", "Do this in ten steps."),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        assert!(passes(
            "please use twenty five credits",
            "Please use 25 credits."
        ));
        assert!(passes(
            "the switch is set to five percent",
            "The switch is set to 5%."
        ));
        assert!(passes("please send one copy", "Please send one copy."));
    }

    #[test]
    fn zero_and_overflow_do_not_erase_a_scale() {
        for amount in ["0", "18446744073709551615", "123456789012345678901"] {
            let input = format!("the total is {amount} million credits");
            assert!(passes(
                &input,
                &format!("The total is {amount} million credits.")
            ));
            assert!(!passes(&input, &format!("The total is {amount} credits.")));
            assert!(!passes(
                &input,
                &format!("The total is {amount} billion credits.")
            ));
        }
    }

    #[test]
    fn allows_spoken_numbers_and_surrounding_punctuation() {
        assert!(passes(
            "three retries on port 5000",
            "3 retries on port 5000."
        ));
        assert!(passes(
            "check @src/config.ts again",
            "Check @src/config.ts, again."
        ));
        assert!(passes("the price is $19.99", "The price is $19.99."));
        assert!(passes(
            "deploy steps build the app test the app release the app",
            "Deploy steps:\n1. Build the app.\n2. Test the app.\n3. Release the app."
        ));
        assert!(!passes(
            "deploy steps build the app test the app release the app",
            "Deploy steps:\n1. Build the app.\n2. Test the app.\n3. Release the app at 9."
        ));
    }

    #[test]
    fn answer_to_a_dictated_question_fails() {
        assert!(!passes(
            "what's the capital of france",
            "The capital of France is Paris."
        ));
        assert!(passes(
            "what's the capital of france",
            "What's the capital of France?"
        ));
    }

    #[test]
    fn joined_paths_numbers_and_small_fixes_pass() {
        assert!(passes(
            "okay so i wanna uh add a function called parse config in the src slash config dot rs file",
            "Okay, so I want to add a function called parse_config in the src/config.rs file."
        ));
        assert!(passes(
            "send me three hundred dollars by five thirty pm",
            "Send me $300 by 5:30 PM."
        ));
    }

    #[test]
    fn dropped_clause_fails() {
        // Real Qwen3-1.7B output: the "onboarding screen" clause is gone.
        let input = "um please review the release checklist and confirm that the download resumes correctly after a network interruption then check the account settings and verify that the selected model remains available after restarting the application and uh also make sure the onboarding screen shows the right shortcut for the push to talk key finally send the complete report to the team tomorrow morning before the stand up";
        let dropped = "Please review the release checklist and confirm that the download resumes correctly after a network interruption. Then check the account settings and verify that the selected model remains available after restarting the application. Finally send the complete report to the team tomorrow morning before the stand up.";
        assert!(!passes(input, dropped));
        let kept = "Please review the release checklist and confirm that the download resumes correctly after a network interruption. Then check the account settings and verify that the selected model remains available after restarting the application. Also make sure the onboarding screen shows the right shortcut for the push-to-talk key. Finally, send the complete report to the team tomorrow morning before the stand-up.";
        assert!(passes(input, kept));
    }

    #[test]
    fn self_correction_passes() {
        assert!(passes(
            "send it by thursday no wait friday",
            "Send it by Friday."
        ));
        assert!(passes(
            "um so like the the test starts now",
            "So the test starts now."
        ));
    }

    #[test]
    fn added_sentence_fails() {
        assert!(!passes(
            "send the report tomorrow",
            "Send the report tomorrow. Let me know if you need anything else."
        ));
    }

    #[test]
    fn paraphrase_drift_fails() {
        assert!(!passes(
            "yeah lets refactor the login handler",
            "I want to completely rewrite the entire authentication subsystem from scratch"
        ));
    }
}
