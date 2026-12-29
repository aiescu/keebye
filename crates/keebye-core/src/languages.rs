//! The languages a person dictates in, for the rules that change words.
//!
//! "Um" is a hesitation in English, "around" in German and "a" in Portuguese. A
//! rule that removes or replaces such a word asks [`Languages`] first. A filler
//! that stays is a blemish and a lost word is damage, so in doubt the word stays.

use crate::cleanup::ends_sentence;

/// Language codes (ISO 639-1). Empty when nothing is known, as on an install
/// from before setup asked for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Languages {
    codes: Vec<String>,
    /// See [`Languages::in_doubt_english`].
    doubt_is_english: bool,
}

/// How much of a sentence shows that it is English.
#[derive(PartialEq)]
enum English {
    Clearly,
    /// It has an English word and none that shows another language.
    Perhaps,
    No,
}

/// Small English words that no other offered language uses every day.
const ENGLISH: &str = "
    the and you your they them their this that these those it its with would could should can what
    how when where why which who if because but please think need know get run ask use about from
    into than there here some any being did does make maybe our today tomorrow yesterday really
    again something anything say said tell going gonna every everything never always only first next
    much many after before without between it's that's there's what's let's i'm i'll i've i'd you're you'll
    we're we'll we've they're don't doesn't didn't can't couldn't won't wouldn't isn't
    now then them him his
";
/// More of them, which Danish, Dutch, Polish or Swedish has too: "Kan I komme?"
const ALSO_NORTHERN: &str = "I we is at of be he she have want are were or";
const NORTHERN: &[&str] = &["da", "nl", "pl", "sv"];
/// Languages that have a word "um".
pub(crate) const UM: &[&str] = &["de", "pt", "hr", "sl", "cs", "sk"];
/// Small words that show another language, even around an English name.
const OTHER: &[(&str, &str)] = &[
    (
        "de",
        "der dem den des das ist und mit von für bei nach im zum zur vom ein eine einen einem einer
        nicht auch noch wir ich sie uns mich sich wie aber oder sind wird wurde zu es auf uhr bitte
        wenn dass aus vor über unter ab ohne durch gegen seit",
    ),
    (
        "pt",
        "de da em uma não é foi para por que se sem meu minha seu sua mais ao tem ele ela os dos",
    ),
    ("es", "de el los una con para por que es se ni mi tu"),
    ("it", "da una con un tu il che di sono se ne mi"),
    (
        "fr",
        "de le les un une et est es que qui je tu il elle nous vous pour dans sur sans se ne ni",
    ),
    (
        "ro",
        "de da un cu pe din este sunt nu să și că ne ni mi se tu el ele",
    ),
    ("hr", "na se ne ni mi za što smo ali kako je da"),
    ("sl", "na se ne ni mi za kaj sem smo ali kako že je da"),
    ("cs", "na se ne ni mi za že ale jak je"),
    ("sk", "na ne ni mi za že ale je som"),
    ("pl", "na się ne nie ni mi za ale jak jest"),
    ("da", "og det den de der jeg ikke på som til af har et"),
    ("sv", "och det den de dem jag inte på som av har är"),
    ("nl", "de het een dat niet voor zijn ik je"),
];

impl Languages {
    /// "en-US" and "EN" count as "en".
    pub fn new(codes: &[String]) -> Self {
        let base = |code: &String| {
            let base = code.trim().split(['-', '_']).next().unwrap_or("");
            base.to_lowercase()
        };
        Self {
            codes: codes.iter().map(base).filter(|c| !c.is_empty()).collect(),
            doubt_is_english: false,
        }
    }

    /// The same languages for the check of a rewritten text. The rules keep a word
    /// in doubt, but a rewrite that took it out of a sentence with English words
    /// did what it was asked for.
    pub(crate) fn in_doubt_english(&self) -> Self {
        Self {
            doubt_is_english: true,
            ..self.clone()
        }
    }

    pub(crate) fn unknown(&self) -> bool {
        self.codes.is_empty()
    }

    pub(crate) fn chosen(&self, code: &str) -> bool {
        self.unknown() || self.codes.iter().any(|c| c == code)
    }

    /// Whether `word`, in lowercase, is a small word of any of them but English. In
    /// "Open jest utils", "jest" is only Polish for somebody who speaks it.
    pub(crate) fn joins_a_sentence(&self, word: &str) -> bool {
        word == "um" && UM.iter().any(|c| self.chosen(c)) || self.other(word)
    }

    fn other(&self, word: &str) -> bool {
        let mut lists = OTHER.iter().filter(|(code, _)| self.chosen(code));
        lists.any(|(_, words)| words.split_whitespace().any(|w| w == word))
    }

    /// Whether the sentence around a word may be in one of the languages `codes`.
    /// `before` and `after` are the text on both sides.
    pub(crate) fn may_be(&self, codes: &[&str], before: &str, after: &str) -> bool {
        let mut possible = codes.iter().filter(|c| self.chosen(c)).peekable();
        if possible.peek().is_none() {
            return false;
        }
        let northern = possible.any(|c| NORTHERN.contains(c));
        self.may_not_be(northern, before, after)
    }

    /// The same for any language but English.
    pub(crate) fn may_not_be_english(&self, before: &str, after: &str) -> bool {
        if !self.unknown() && self.codes.iter().all(|c| c == "en") {
            return false;
        }
        let northern = NORTHERN.iter().any(|c| self.chosen(c));
        self.may_not_be(northern, before, after)
    }

    fn may_not_be(&self, northern: bool, before: &str, after: &str) -> bool {
        let shows = |whole| self.english(northern, before, after, whole);
        !self.chosen("en")
            || match shows(false) {
                English::Clearly => false,
                English::Perhaps => !self.doubt_is_english,
                // "Legal um signed off." can stand in the middle of an English letter.
                English::No => !self.doubt_is_english || shows(true) == English::No,
            }
    }

    /// One English word after the place in question proves nothing, unless it is
    /// "the", because it can start a name: "Criei um how to". Nor does "I", which is
    /// "and" in Croatian. `whole` looks at all of the text, not only the sentence.
    fn english(&self, northern: bool, before: &str, after: &str, whole: bool) -> English {
        // IT and IST are no small words.
        let acronym = |w: &str| w.chars().nth(1).is_some_and(char::is_uppercase);
        let small = |list: &str, w: &str| {
            let lower = w.to_lowercase();
            !acronym(w) && list.split_whitespace().any(|l| l == w || l == lower)
        };
        let english = |w: &String| small(ENGLISH, w) || !northern && small(ALSO_NORTHERN, w);
        let bare = |w: &&str| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .replace('’', "'")
        };
        let before: Vec<&str> = before.split_whitespace().collect();
        let after: Vec<&str> = after.split_whitespace().collect();
        let ends = |w: &&str| !whole && ends_sentence(w);
        let start = before.iter().rposition(ends);
        let end = after.iter().position(ends);
        let mut said: Vec<String> = before[start.map_or(0, |n| n + 1)..]
            .iter()
            .map(bare)
            .collect();
        let shows = |w: &String| w != "I" && english(w);
        let shown = said.iter().any(shows);
        said.extend(after[..end.map_or(after.len(), |n| n + 1)].iter().map(bare));
        if said
            .iter()
            .any(|w| !acronym(w) && self.other(&w.to_lowercase()))
        {
            return English::No;
        }
        if shown
            || said.iter().filter(|w| english(w)).count() > 1
            || said.iter().any(|w| w == "the")
        {
            return English::Clearly;
        }
        if said.iter().any(shows) {
            return English::Perhaps;
        }
        English::No
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_is_only_english_if_that_is_possible_and_clear() {
        let may_be_german = |chosen: &[&str], text: &str| {
            let chosen: Vec<String> = chosen.iter().map(|c| c.to_string()).collect();
            let (before, after) = text.split_once("um").unwrap();
            Languages::new(&chosen).may_be(&["de"], before, after)
        };
        let english = "I think um we should go";
        assert!(may_be_german(&["de-DE"], english));
        assert!(!may_be_german(&["DE", "en"], english));
        assert!(!may_be_german(&[], english));
        assert!(!may_be_german(&["en", "ro"], "Treffen um drei"));
        for unclear in [
            "Treffen um drei",
            "Das Meeting ist um three",
            "Startet um how to",
            "Yes, you can. Treffen um drei. What is it?",
        ] {
            assert!(may_be_german(&[], unclear), "{unclear}");
            assert!(may_be_german(&["en", "de"], unclear), "{unclear}");
        }
    }
}
