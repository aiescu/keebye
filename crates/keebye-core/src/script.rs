//! Writing systems: which languages are written in Latin letters, and which
//! text is.
//!
//! Parakeet-TDT v3 picks the language itself, with no input to pin it. On
//! unclear audio it can drift into Russian and type Cyrillic ("Гит пуш даш
//! даш форс" for "git push dash dash force"). A speaker whose languages are
//! all written in Latin letters never wants that, so the decoder is told to
//! choose only among the Latin tokens of its vocabulary ([`latin_only`]
//! decides when, [`is_latin`] which tokens).

/// Language codes (ISO 639-1, as the `languages` setting stores them) of
/// languages written in the Latin alphabet. A code not on this list
/// (Russian, Greek, Ukrainian, Serbian, Chinese, an unknown code) keeps
/// every script available.
const LATIN_LANGUAGES: &[&str] = &[
    "en", "ro", "de", "fr", "es", "it", "pt", "nl", "pl", "cs", "sk", "sl", "hr", "bs", "hu", "fi",
    "et", "lv", "lt", "sv", "da", "no", "nb", "nn", "is", "ga", "cy", "mt", "sq", "tr", "az", "uz",
    "id", "ms", "vi", "tl", "sw", "ca", "eu", "gl", "af", "eo", "la", "lb",
];

/// Whether every language in `languages` is written in Latin letters. False
/// for an empty list: nothing is known, so nothing is restricted.
pub fn latin_only(languages: &[String]) -> bool {
    !languages.is_empty()
        && languages.iter().all(|code| {
            // "en-US" and "EN" count as "en".
            let base = code.split(['-', '_']).next().unwrap_or("").to_lowercase();
            LATIN_LANGUAGES.contains(&base.as_str())
        })
}

/// Whether every letter in `text` is a Latin letter. Digits, punctuation,
/// symbols and the SentencePiece word mark `▁` are not letters, so a token
/// made only of them counts as Latin.
pub fn is_latin(text: &str) -> bool {
    text.chars()
        .all(|c| !c.is_alphabetic() || is_latin_letter(c))
}

/// `text` with Cyrillic and Greek letters written out in Latin ones
/// (a plain, readable romanisation, not a standard); everything else kept.
pub fn to_latin(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        match ROMAN.iter().find(|(from, _)| *from == lower) {
            Some((_, to)) if c != lower => {
                // Upper case: only the first letter of "Sh", "Yu"...
                let mut chars = to.chars();
                if let Some(first) = chars.next() {
                    out.extend(first.to_uppercase());
                    out.push_str(chars.as_str());
                }
            }
            Some((_, to)) => out.push_str(to),
            None => out.push(c),
        }
    }
    out
}

/// Lowercase Cyrillic (Russian, Ukrainian, Bulgarian, Belarusian) and Greek
/// letters and how [`to_latin`] writes them.
const ROMAN: &[(char, &str)] = &[
    ('а', "a"),
    ('б', "b"),
    ('в', "v"),
    ('г', "g"),
    ('д', "d"),
    ('е', "e"),
    ('ё', "yo"),
    ('ж', "zh"),
    ('з', "z"),
    ('и', "i"),
    ('й', "y"),
    ('к', "k"),
    ('л', "l"),
    ('м', "m"),
    ('н', "n"),
    ('о', "o"),
    ('п', "p"),
    ('р', "r"),
    ('с', "s"),
    ('т', "t"),
    ('у', "u"),
    ('ф', "f"),
    ('х', "kh"),
    ('ц', "ts"),
    ('ч', "ch"),
    ('ш', "sh"),
    ('щ', "shch"),
    ('ъ', ""),
    ('ы', "y"),
    ('ь', ""),
    ('э', "e"),
    ('ю', "yu"),
    ('я', "ya"),
    ('і', "i"),
    ('ї', "yi"),
    ('є', "ye"),
    ('ґ', "g"),
    ('ў', "u"),
    ('α', "a"),
    ('ά', "a"),
    ('β', "v"),
    ('γ', "g"),
    ('δ', "d"),
    ('ε', "e"),
    ('έ', "e"),
    ('ζ', "z"),
    ('η', "i"),
    ('ή', "i"),
    ('θ', "th"),
    ('ι', "i"),
    ('ί', "i"),
    ('ϊ', "i"),
    ('ΐ', "i"),
    ('κ', "k"),
    ('λ', "l"),
    ('μ', "m"),
    ('ν', "n"),
    ('ξ', "x"),
    ('ο', "o"),
    ('ό', "o"),
    ('π', "p"),
    ('ρ', "r"),
    ('σ', "s"),
    ('ς', "s"),
    ('τ', "t"),
    ('υ', "y"),
    ('ύ', "y"),
    ('ϋ', "y"),
    ('ΰ', "y"),
    ('φ', "f"),
    ('χ', "ch"),
    ('ψ', "ps"),
    ('ω', "o"),
    ('ώ', "o"),
];

fn is_latin_letter(c: char) -> bool {
    matches!(c as u32,
        0x0041..=0x005A | 0x0061..=0x007A // Basic Latin
        | 0x00AA | 0x00BA                 // ª º
        | 0x00C0..=0x024F                 // Latin-1 Supplement, Extended-A/B
        | 0x0250..=0x02AF                 // IPA extensions
        | 0x1E00..=0x1EFF                 // Latin Extended Additional
        | 0x2C60..=0x2C7F | 0xA720..=0xA7FF // Latin Extended-C/D
        | 0xFB00..=0xFB06                 // ligatures (ﬁ)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn langs(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn english_and_romanian_are_latin_only() {
        assert!(latin_only(&langs(&["en", "ro"])));
        assert!(latin_only(&langs(&["en"])));
        assert!(latin_only(&langs(&["EN-us", "de"])));
    }

    #[test]
    fn any_other_script_or_unknown_code_lifts_the_restriction() {
        assert!(!latin_only(&langs(&["en", "ru"])));
        assert!(!latin_only(&langs(&["el"])));
        assert!(!latin_only(&langs(&["uk", "ro"])));
        assert!(!latin_only(&langs(&["en", "xx"])));
        assert!(!latin_only(&[]));
    }

    #[test]
    fn latin_tokens_include_romanian_letters_digits_and_marks() {
        for token in [
            "▁git", "ș", "ț", "ă", "â", "î", "ş", "ß", "é", "ñ", "ø", "▁", "12", ".", "'", "<blk>",
            "",
        ] {
            assert!(is_latin(token), "{token}");
        }
    }

    #[test]
    fn cyrillic_is_written_out_in_latin_letters() {
        // What Parakeet typed for the owner's "git push dash dash force".
        assert_eq!(to_latin("Гит пуш даш даш форс"), "Git push dash dash fors");
        assert_eq!(
            to_latin("Привет, это мой первый тест."),
            "Privet, eto moy pervyy test."
        );
        assert_eq!(
            to_latin("Щука, жёлтый, Юля, Ёж"),
            "Shchuka, zhyoltyy, Yulya, Yozh"
        );
        assert_eq!(to_latin("Їжак, Ґанок, ліс"), "Yizhak, Ganok, lis");
        assert_eq!(to_latin("Λόγος"), "Logos");
    }

    #[test]
    fn latin_text_passes_through_untouched() {
        for text in [
            "git push --force",
            "Ce faci? Mergem la școală.",
            "naïve café",
            "",
        ] {
            assert_eq!(to_latin(text), text);
        }
    }

    #[test]
    fn cyrillic_greek_and_cjk_tokens_are_not_latin() {
        for token in ["▁Гит", "ш", "▁пуш", "α", "▁λόγος", "中", "ア", "ע"] {
            assert!(!is_latin(token), "{token}");
        }
    }
}
