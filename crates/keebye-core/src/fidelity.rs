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
//! safeguards recognize the negations of the languages the app offers.

use std::collections::HashMap;

use crate::languages::Languages;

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
/// Dropped-content guard: a cleanup may drop one spoken word in five, at most
/// three however long the text is, and never the end. `JOINERS` do not use up
/// the three, for up to `3 + words / 10` in all. Stutters and spoken punctuation
/// do not count. Fillers and what the speaker took back may come on top, up to
/// `6 + words / 10` in all. The 50% overlap floor alone let Qwen3-1.7B silently
/// drop a whole clause of a 70-word dictation, and allows half of a short one.
const DROP_ONE_IN: usize = 5;
const DROP_BASE: usize = 3;
const DROP_BASE_WITH_FILLERS: usize = 6;
const DROP_PER_INPUT_WORDS: usize = 10;
/// Words that open a dictation and may go: "okay so the meeting is at noon".
const OPENERS: &str = "
    ok okay so well yeah hey alright anyway basically actually
    deci păi bun practic also naja alors bon ben bah donc bueno pues entonces
    allora quindi beh então bom więc dus nou alltså
";
/// Words that join or soften sentences and go when a long one is broken up.
const JOINERS: &str = "
    and so then but just really basically
    și deci dar apoi practic
    und dann aber halt eigentlich irgendwie
    et donc puis alors voilà y entonces pues pero
    poi però quindi allora praticamente então aí basicamente
    dus gewoon eigenlijk więc ale potem
";
/// What people say between a mistake and its correction.
const CORRECTIONS: &str = "no wait, wait no, scratch that, sorry, scuze, pardon, perdón";
/// The same, but also said just to fill.
const CORRECTIONS_OR_FILLERS: &str = "i mean, i meant, actually, adică, ich meine, je veux dire, \
    quiero decir, voglio dire, cioè, quer dizer";
const FILLERS: &str = "like, er, you know";
/// Where a false start breaks off: "can we can you", "i want to i need to".
const UNFINISHED: &str = "
    i we he she they to the a an can could should would will is are was were have had
    ich wir er zu der die das ein eine kann könnte will wollte möchte würde habe war
    je on il elle de le la un une veux voudrais peux ai
    eu să vreau voiam pot aș am o yo quiero quería puedo el
    io voglio volevo posso quero queria um uma
";

/// What has a number and no time: "room one twenty three".
const NUMBERED: &str = "
    room flight page gate route highway chapter section line number apartment suite extension
";

/// Negations in the languages the app offers. A sentence with one keeps every
/// word in its place: a rejected cleanup costs little, a reversed instruction
/// a lot. `*` stands for any ending.
const NEGATIONS: &str = "
    no not never without nobody none neither nor nothing nowhere hardly barely
    nu fără fara niciodată niciodata nimeni nimănui nimic nici nicio niciun*
    nicăieri nicaieri nicidecum deloc
    nicht nichts nie niemals niemand* nirgends nirgendwo ohne weder nein kein* kaum
    pas jamais rien aucun* sans non nulle nullement guère n'*
    nunca jamás nada nadie tampoco ningún ningun*
    niente nulla nessun* senza nemmeno neppure
    não ninguém nenhum* nem tampouco
    niet niets niks geen* nooit nergens zonder nee nauwelijks
    ikke aldrig ingen intet ingenting uden hverken nej ej næppe
    inte inget inga utan varken icke ingenstans knappast
    nigdy nikt nikogo nikomu nic niczego niczym nigdzie bez żaden żadn*
    není nikdy nikdo nikoho nikde žádn* nemá*
    nikto nič ničoho žiaden žiadn*
    nisem nisi nismo niste niso nikoli nihče nikjer brez noben* nima* noče*
    nije nisam nisu nikad* nitko nikoga ništa nigdje niti nijed* neću neće* nemoj* nema*
    не няма* никога никой нищо никъде нито недей* без
    нет нету никогда никто никого никому ничто ничего нигде никуда нельзя никак*
    ні ніколи ніхто нікого нікому ніщо нічого ніде немає нема жоден жодн* ніяк*
    δεν δε μην μη όχι ποτέ κανείς κανένας κανέναν κανένα καμία τίποτα τίποτε
    πουθενά χωρίς δίχως ούτε μήτε ουδέποτε
    nincs* sincs* soha sohasem sosem sose semmi* senki* sehol sehova sehonnan nélkül
    emme ette eivät älä älkää ilman enkä etkä eikä emmekä ettekä eivätkä
    enkö etkö eikö emmekö ettekö eivätkö
    pole polnud ära ärge ilma ega
    nav nekad neviens neviena nekas neko nekur nevis nē
    nėra niekada niekas nieko niekur joks jokia jokio jokių
    mhux mhix mhijiex mhuwiex mhumiex m'hemm* m'għand* qatt xejn ħadd mingħajr bla
";
/// Negations in one language and everyday words in another: "ne" is French
/// for "not" and Romanian for "us". Only their number has to stay the same.
const MAYBE_NEGATIONS: [&str; 11] = [
    "ne", "ni", "ни", "ei", "ani", "mai", "ma", "sin", "sem", "noch", "mitte",
];
/// What turns a word into its opposite: "invalid", "ungültig", "nevím".
const OPPOSITE_PREFIXES: [&str; 27] = [
    "ne", "не", "nie", "un", "in", "im", "il", "ir", "non", "dis", "des", "dés", "dez", "de", "dé",
    "en", "on", "без", "бес", "u", "o", "mis", "miss", "mal", "mé", "epä", "eba",
];

/// Returns true when `output` is a plausible cleaned-up version of `input`
/// (retains most of the spoken words, no runaway expansion or repetition).
/// Used to reject LLM hallucination/regurgitation and fall back to rule-based.
pub fn passes(input: &str, output: &str, languages: &Languages) -> bool {
    if output.trim().is_empty() {
        return false;
    }

    // Inside quotes the spelling itself can be the point of the dictation.
    if !keeps_quotes(input, output) {
        return false;
    }

    // Everywhere else both texts spell their values the same way.
    let english = input
        .split_whitespace()
        .any(|w| matches!(literal(w).to_lowercase().as_str(), "hundred" | "thousand"));
    let written = |text: &str| written(text, english);
    let in_tokens = tokenize(&written(input));
    let out_tokens = tokenize(&written(output));

    // Nothing was spoken to support an invented answer, or no word is left.
    if in_tokens.is_empty() || out_tokens.is_empty() {
        return in_tokens.len() == out_tokens.len();
    }

    // An "um" that the rules keep only in doubt may go: "deploy um tomorrow".
    let languages = &languages.in_doubt_english();
    // The "no" of "thursday no wait friday" negates nothing.
    let words = |text: &str| tokenize(&written(&crate::cleanup::strip_fillers(text, languages)));
    let content = words(input);
    let taken_back = taken_back(
        &content,
        &out_tokens,
        &mut lost_words(&content, &out_tokens),
    );
    let negated = content
        .iter()
        .enumerate()
        .any(|(i, w)| is_negation(w) && !(w == "no" && taken_back.contains(&i)))
        || out_tokens.iter().any(|w| is_negation(w));

    // Word for word the same, apart from punctuation, contractions, asides
    // and what the speaker said twice in a row.
    let heard = words(&without_asides(input, negated));
    let shown = words(&without_asides(output, negated));
    let spelled = spelled_out(heard.clone());
    let said = without_repeats(spelled.clone());
    let kept = spelled_out(shown.clone());
    let same =
        in_tokens == out_tokens || content == words(output) || kept == spelled || kept == said;

    // Two actions can start with the same words but refer to different
    // objects. Preserve word order across the whole negative instruction.
    if !same && (negated || reverses_a_word(&content, &out_tokens)) {
        return false;
    }

    if !directions(&content).eq(directions(&out_tokens))
        || !preserves_literals(
            &written(input),
            &written(output),
            input.contains(|c: char| c.is_ascii_digit()),
        )
    {
        return false;
    }
    // Two words that only look like a stutter: "Kommer I i morgen?".
    let pairs = |text: &str| crate::cleanup::pairs(text, languages);
    if pairs(input) > pairs(output) {
        return false;
    }
    if same {
        return true;
    }

    // Overlap guard: at least MIN_INPUT_RETAINED of the input's word
    // occurrences must be matchable against the output's token multiset.
    let mut lost = lost_words(&in_tokens, &out_tokens);
    lost.retain(|&i| !is_symbol_now(&in_tokens[i], output));
    let retained = 1.0 - lost.len() as f64 / in_tokens.len() as f64;
    if retained < MIN_INPUT_RETAINED {
        return false;
    }

    // Dropped-content guard, on the input without its fillers and stutters.
    let mut gained = lost_words(&kept, &said);
    gained.retain(|&i| !in_tokens.contains(&kept[i]));
    if drops_content(&said, &kept, &gained, output)
        || !same_order(&said, &kept)
        || drops_he(input, &said, &kept, languages)
    {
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
    let novel = novel_words(&in_tokens, &out_tokens).len();
    novel <= NOVEL_BASE + in_tokens.len() / NOVEL_PER_INPUT_WORDS
        && !adds_text(&heard, &shown, output)
}

fn is_negation(word: &str) -> bool {
    let word = word.replace('’', "'");
    // "Nu-l", but "n-am" is already two words.
    let bound = word
        .strip_prefix("nu")
        .is_some_and(|s| s.starts_with(HYPHENS));
    bound
        || NEGATIONS
            .split_whitespace()
            .any(|negation| match negation.strip_suffix('*') {
                Some(stem) => word.starts_with(stem),
                None => word == negation,
            })
}

/// Whether the output lost or gained a possible negation, or has the opposite
/// of a spoken word: "valid" for "invalid", "disable" for "enable".
fn reverses_a_word(content: &[String], out_tokens: &[String]) -> bool {
    let count = |tokens: &[String], word: &str| tokens.iter().filter(|t| *t == word).count();
    if MAYBE_NEGATIONS
        .iter()
        .any(|word| count(content, word) != count(out_tokens, word))
    {
        return true;
    }
    // Finnish "en tiedä" is "I don't know", and "tiedän" is "I know".
    let affirmed = |negative: &[String], other: &[String]| {
        negative.windows(2).any(|pair| {
            let ending = match pair[0].as_str() {
                "en" => 'n',
                "et" => 't',
                _ => return false,
            };
            let verb = format!("{}{ending}", pair[1]);
            other.contains(&verb) && !negative.contains(&verb)
        })
    };
    if affirmed(content, out_tokens) || affirmed(out_tokens, content) {
        return true;
    }
    let lost: Vec<&String> = content.iter().filter(|w| !out_tokens.contains(w)).collect();
    let gained: Vec<&String> = out_tokens.iter().filter(|w| !content.contains(w)).collect();
    let changed = |prefix: &str| lost.iter().chain(&gained).any(|w| *w == prefix);
    // The word itself and what is left without a prefix.
    let roots = |word: &'_ str| -> Vec<String> {
        let bare = OPPOSITE_PREFIXES.iter().filter_map(|prefix| {
            let root = word.strip_prefix(prefix)?.trim_start_matches(HYPHENS);
            // "Til" may become "until", and "on line" "online".
            let short = if matches!(*prefix, "ne" | "не") {
                2
            } else {
                4
            };
            (root.chars().count() >= short && !changed(prefix)).then(|| root.to_owned())
        });
        std::iter::once(word.to_owned()).chain(bare).collect()
    };
    lost.iter().any(|lost| {
        let spoken = roots(lost);
        gained
            .iter()
            .any(|gained| roots(gained).iter().any(|root| spoken.contains(root)))
    })
}

/// Positions of what the speaker took back ("thursday no wait friday") or only
/// said to fill ("it was you know great"), if the output followed. "There is no
/// wait time" takes nothing back.
fn taken_back(said: &[String], kept: &[String], lost: &mut [usize]) -> Vec<usize> {
    let mut back: Vec<usize> = Vec::new();
    for i in 1..said.len() {
        let Some((len, corrects, fills)) = aside(said, i) else {
            continue;
        };
        let end = i + len;
        // Which "you" is gone can be open. Prefer the one in "you know".
        for w in i..end {
            let same = |l: &&mut usize| !back.contains(l) && said[**l] == said[w];
            if !lost.contains(&w) {
                if let Some(other) = lost.iter_mut().find(same) {
                    *other = w;
                }
            }
        }
        let is_lost = |w: &usize| lost.contains(w) && !back.contains(w);
        if !(i..end).all(|w| is_lost(&w)) {
            continue;
        }
        // The mistake is what is gone right before the aside. "Tell him to
        // wait, no calls" has none, and "I am so sorry" corrects nothing.
        let start = (0..i).rev().take_while(is_lost).last().unwrap_or(i);
        let nearby = &said[i.saturating_sub(3)..i];
        let apology = said[i] == "sorry" && nearby.windows(2).any(|w| w == ["i", "am"]);
        let corrected = corrects
            && !apology
            && said[start..i].iter().any(|w| !listed(UNFINISHED, w))
            && said[..i - 1].iter().any(|w| kept.contains(w))
            && (end..said.len()).any(|w| !is_lost(&w));
        // "The shapes like the shapes" is said again after the filler.
        let filled = fills && said[end..].starts_with(&said[start..i]);
        if corrected || filled {
            back.extend(start..end);
        }
    }
    lost.sort_unstable();
    back
}

/// The aside that starts at `i`: its length, and whether it can correct or fill.
fn aside(said: &[String], i: usize) -> Option<(usize, bool, bool)> {
    [
        (CORRECTIONS, true, false),
        (CORRECTIONS_OR_FILLERS, true, true),
        (FILLERS, false, true),
    ]
    .into_iter()
    .find_map(|(asides, corrects, fills)| {
        asides.split(", ").find_map(|aside| {
            let len = aside.split(' ').count();
            let found = said[i..].iter().take(len).eq(aside.split(' '));
            found.then_some((len, corrects, fills))
        })
    })
}

/// Whether a correction is gone together with its aside, so "by thursday i mean
/// friday" is still Thursday or no day at all. The correction goes up to the
/// first new word: "an maria" in "an anna ich meine an maria".
fn lost_correction(said: &[String], lost: &[usize]) -> bool {
    lost.iter().filter(|&&i| i > 0).any(|&i| {
        let Some((len, true, _)) = aside(said, i) else {
            return false;
        };
        let mut start = i + len;
        if !(i..start).all(|w| lost.contains(&w)) {
            return false;
        }
        // "I mean actually friday", "i mean well friday".
        while let Some(word) = said.get(start) {
            start += match aside(said, start) {
                Some((len, ..)) => len,
                None if listed(OPENERS, word) => 1,
                None => break,
            };
        }
        let said_again = |from: usize| {
            let pairs = said[from..i].iter().zip(&said[start..]);
            pairs.take_while(|(before, after)| before == after).count()
        };
        let end = start + (0..i).map(said_again).max().unwrap_or(0);
        let Some(correction) = said.get(start..=end) else {
            return false;
        };
        // Of two equal words the first counts as lost. While the mistake is
        // still there, it is the one in the correction that went.
        let mistake_stayed = !lost.contains(&(i - 1));
        lost.iter()
            .any(|&l| l == end || (mistake_stayed && correction.contains(&said[l])))
    })
}

fn listed(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|w| w == word)
}

/// Whether the output lost more than a cleanup may drop. `gained` are the
/// positions of the words in `kept` that were never spoken.
fn drops_content(said: &[String], kept: &[String], gained: &[usize], output: &str) -> bool {
    // "That's the point" ends with the word, not with a spoken full stop.
    let end = said
        .iter()
        .rposition(|w| !is_symbol_now(w, output) || kept.last() == Some(w));
    let said = &said[..end.map_or(0, |end| end + 1)];
    let openers = said.iter().take_while(|w| listed(OPENERS, w)).count();
    let spoken = said.len() - openers;
    let mut lost = lost_words(said, kept);
    let back = taken_back(said, kept, &mut lost);
    if lost_correction(said, &lost) {
        return true;
    }
    lost.retain(|&i| i >= openers && !is_symbol_now(&said[i], output));
    if lost.len() > DROP_BASE_WITH_FILLERS + spoken / DROP_PER_INPUT_WORDS {
        return true;
    }
    lost.retain(|i| !back.contains(i));
    // The prompt asks for fillers to be removed. An "um" or "uh" that is still here
    // is none: "um 14 Uhr", "um carro", "uh huh".
    if lost
        .iter()
        .any(|&i| matches!(said[i].as_str(), "um" | "uh"))
    {
        return true;
    }
    // A model that stops early loses the end. The last word may be a fixed one,
    // or the day of "5 May".
    let end = (0..said.len()).rev().find(|i| !back.contains(i));
    let last = kept.len().checked_sub(1);
    let same_end = kept.last() == end.map(|i| &said[i])
        || kept.last().is_some_and(|w| numeric(w))
        || gained.last().copied() == last;
    if !same_end {
        return true;
    }
    // "Buy milk buy eggs" may say "buy" once.
    if lost.iter().all(|&i| kept.contains(&said[i])) && lost.len() * 2 < spoken {
        return false;
    }
    let (mut dropped, mut joiners) = (0, 0);
    for run in lost.chunk_by(|a, b| a + 1 == *b) {
        let (before, after) = neighbours(said, run);
        // A misheard word that was fixed has a new one in its place.
        let fixed = between(kept, gained, (before, after));
        if after.is_none() && fixed < run.len() {
            return true;
        }
        let (first, last) = (&said[run[0]], &said[run[run.len() - 1]]);
        // "Vitamin a vitamin d" are two things.
        let false_start = run.len() <= 3
            && after == Some(first)
            && listed(UNFINISHED, first)
            && listed(UNFINISHED, last);
        if !false_start {
            dropped += run.len().saturating_sub(fixed);
            joiners += run.iter().filter(|&&i| listed(JOINERS, &said[i])).count();
        }
    }
    let most = DROP_BASE + joiners.min(spoken / DROP_PER_INPUT_WORDS);
    dropped > most.min(spoken / DROP_ONE_IN)
}

/// Whether the output lost an "er" that may be a word: "he" in German, "is" in
/// Danish, "there" in Dutch and "you" in Swedish.
fn drops_he(input: &str, said: &[String], kept: &[String], languages: &Languages) -> bool {
    let words: Vec<&str> = input.split_whitespace().collect();
    let is_word = |(i, w): (usize, &&str)| {
        matches!(w.trim_matches(|c: char| !c.is_alphanumeric()), "er" | "Er")
            && languages.may_be(
                &["de", "da", "nl", "sv"],
                &words[..i].join(" "),
                &words[i + 1..].join(" "),
            )
    };
    lost_words(said, kept).iter().any(|&i| said[i] == "er") && words.iter().enumerate().any(is_word)
}

/// Whether the words that both texts say equally often come in the same order.
/// "Anna owes Bob" is not "Bob owes Anna", and "is it ready" asks what "it is
/// ready" states. `preserves_literals` compares the figures, and "15 January"
/// may become "January 15".
fn same_order(said: &[String], kept: &[String]) -> bool {
    let mut more: HashMap<&str, isize> = HashMap::new();
    for word in said {
        *more.entry(word).or_insert(0) += 1;
    }
    for word in kept {
        *more.entry(word).or_insert(0) -= 1;
    }
    let shared = |word: &&String| more[word.as_str()] == 0 && !numeric(word);
    said.iter().filter(shared).eq(kept.iter().filter(shared))
}

/// How many of the `picked` words stand between these two neighbours.
fn between(words: &[String], picked: &[usize], place: (Option<&String>, Option<&String>)) -> usize {
    picked
        .chunk_by(|a, b| a + 1 == *b)
        .find(|run| neighbours(words, run) == place)
        .map_or(0, |run| run.len())
}

/// The words around a run of positions.
fn neighbours<'a>(words: &'a [String], run: &[usize]) -> (Option<&'a String>, Option<&'a String>) {
    let before = run[0].checked_sub(1).map(|i| &words[i]);
    (before, words.get(run[run.len() - 1] + 1))
}

/// Spoken punctuation or the number of a list item that is now a symbol or a
/// line of the output.
fn is_symbol_now(word: &str, output: &str) -> bool {
    let symbols: &[char] = match word {
        "comma" | "virgulă" | "komma" | "virgule" | "coma" | "virgola" | "vírgula" => &[','],
        "period" | "dot" | "punct" | "punkt" | "point" | "punto" | "ponto" => &['.'],
        "colon" => &[':'],
        "slash" => &['/'],
        "dash" | "hyphen" => &['-'],
        "underscore" => &['_'],
        "question" => &['?'],
        "exclamation" => &['!'],
        "mark" => &['?', '!'],
        "new" | "line" | "paragraph" => &['\n'],
        _ if ordinal(&[word.to_owned()]).is_some() => &['\n'],
        _ => return false,
    };
    output.contains(symbols)
}

/// `text` without the hesitations a cleanup drops from a negative sentence:
/// "euh", "like" and "you know" between commas, "so" and "well" that open a
/// sentence. Without the commas they can be the verb of the instruction.
fn without_asides(text: &str, negated: bool) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let opens = kept.last().is_none_or(|w| w.ends_with(['.', '!', '?']));
        let set_off = opens || kept.last().is_some_and(|w| w.ends_with(','));
        let pair = words.peek().map(|next| format!("{word} {next}"));
        let aside = |phrase: &str| match phrase.to_lowercase().as_str() {
            "like," | "gen," | "genre," | "tipo," | "you know," => set_off,
            "so," | "well," => opens,
            // Later on it can also correct: "Thursday. I mean, Friday".
            "i mean," => kept.is_empty() || (opens && negated),
            phrase => matches!(
                phrase.trim_end_matches([',', '.', '…']),
                "äh" | "ähm"
                    | "öh"
                    | "öhm"
                    | "øh"
                    | "øhm"
                    | "euh"
                    | "heu"
                    | "eh"
                    | "ehm"
                    | "hm"
                    | "hmm"
                    | "uhm"
                    | "ăă"
                    | "ээ"
                    | "эм"
            ),
        };
        if pair.is_some_and(|pair| aside(&pair)) {
            words.next();
        } else if !aside(word) {
            kept.push(word);
        }
    }
    kept.join(" ")
}

/// Contractions in full and hyphens opened, so "it's" equals "it is" and
/// "follow-up" equals "follow up".
fn spelled_out(tokens: Vec<String>) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for token in tokens {
        let (word, ending) = token.split_once(['\'', '’']).unwrap_or((&token, ""));
        let verb = match (word, ending) {
            ("gonna", "") => "going to",
            ("wanna", "") => "want to",
            ("i", "m") => "i am",
            ("let", "s") => "let us",
            (_, "re") => "are",
            (_, "ve") => "have",
            (_, "ll") => "will",
            (
                "it" | "that" | "there" | "here" | "he" | "she" | "what" | "who" | "where" | "how",
                "s",
            ) => "is",
            _ => {
                words.extend(token.split(HYPHENS).map(str::to_owned));
                continue;
            }
        };
        if !verb.contains(' ') {
            words.push(word.to_owned());
        }
        words.extend(verb.split(' ').map(str::to_owned));
    }
    words
}

/// Collapse a phrase said twice in a row ("I was, I was not there"). Longer
/// single words stay: "don't commit commit messages" has a verb and an object.
/// So does a doubled negation: "not not" is not a stutter.
fn without_repeats(tokens: Vec<String>) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for token in tokens {
        words.push(token);
        for n in 1..=12.min(words.len() / 2) {
            let (before, last) = words.split_at(words.len() - n);
            if before.ends_with(last)
                && (n > 1 || last[0].chars().count() <= 3)
                && !last.iter().all(|w| is_negation(w))
            {
                words.truncate(words.len() - n);
                break;
            }
        }
    }
    words
}

// Keep the order of changes, including "a 5% decrease". Limit the window
// and require an adjacent value, a unit or a quantity cue so "raise a ticket
// about task 17" and "clean up the files" are still ordinary prose.
fn directions(tokens: &[String]) -> impl Iterator<Item = bool> + '_ {
    let amount = |w: &str| w.starts_with(|c: char| c.is_ascii_digit());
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

// Inside quotes even a filler, a repeated word or a single letter can
// be the point of the dictation. Consume each occurrence just once.
fn keeps_quotes(input: &str, output: &str) -> bool {
    let mut remaining = output;
    crate::cleanup::quoted_literals(input).all(|quoted| {
        let found = remaining.split_once(quoted);
        remaining = found.map_or(remaining, |(_, rest)| rest);
        found.is_some()
    })
}

// Compare the original spellings before tokenization can strip a minus
// sign or @, or lowercase a case-sensitive path. Use a single forward
// scan so swapped ports and missing duplicate digits are rejected too.
fn preserves_literals(input: &str, output: &str, said_figures: bool) -> bool {
    let spoken = measurements(input.split_whitespace().map(literal));
    let multiline = output.contains('\n');
    let matches = |said_markers: bool| {
        let mut rendered = Vec::new();
        let mut list_index = 1;
        for line in output.lines() {
            for (i, raw) in line.split_whitespace().enumerate() {
                let word = literal(raw);
                let marker = multiline && i == 0 && raw.strip_suffix(['.', ')']) == Some(word);
                if marker && !said_markers && word.parse() == Ok(list_index) {
                    list_index += 1;
                } else {
                    rendered.push(word);
                }
            }
        }
        let rendered = measurements(rendered.into_iter());
        let mut required = spoken
            .iter()
            .filter(|word| {
                word.contains(char::is_numeric)
                    || is_flag(word)
                    || crate::cleanup::looks_like_identifier(word)
            })
            .peekable();
        for word in &rendered {
            if required.peek() == Some(&word) {
                required.next();
            } else if is_flag(word) {
                // Flag names are case-sensitive. Even an added one may change
                // what a pasted command does.
                return false;
            }
        }
        required.next().is_none()
            && quantities(spoken.iter().copied()) == quantities(rendered.iter().copied())
    };
    // Sequential list markers are formatting, not new quantities, unless the
    // dictation has them as figures.
    matches(false) || (said_figures && matches(true))
}

/// Output words the speaker did not say. A word counts as said when every
/// alphanumeric piece of it was spoken ("src/config.rs" from "src slash config
/// dot rs", "parse_config" from "parse config"); digits never count, since
/// spoken numbers are written as figures ("five thirty" -> "5:30").
fn novel_words(in_tokens: &[String], out_tokens: &[String]) -> Vec<usize> {
    // "Git hub" may become "GitHub".
    let joined: Vec<String> = in_tokens.windows(2).map(|pair| pair.concat()).collect();
    let spoken: std::collections::HashSet<&str> = in_tokens
        .iter()
        .chain(&joined)
        .flat_map(|t| t.split(|c: char| !c.is_alphanumeric()))
        .filter(|p| !p.is_empty())
        .collect();
    let novel = |t: &String| {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|p| !p.is_empty())
            .any(|p| !spoken.contains(p) && !p.chars().all(|c| c.is_numeric()))
    };
    (0..out_tokens.len())
        .filter(|&i| novel(&out_tokens[i]))
        .collect()
}

/// Added-text guard: a cleanup adds small words one at a time ("the meeting is
/// at noon") and none after the last one. "Here is the cleaned transcript:" in
/// front and "Thank you." at the end are more than that.
fn adds_text(said: &[String], kept: &[String], output: &str) -> bool {
    // An opener that went makes no room for other words.
    let gone = said
        .iter()
        .take_while(|w| listed(OPENERS, w) && !kept.iter().take(3).any(|k| k == *w));
    let said = &said[gone.count()..];
    let lost = lost_words(said, kept);

    // "Sure!" and "Transcript:" stand alone between two marks. "OK," is no
    // more than an opener, and "1." the number of a step.
    let text = output.to_lowercase();
    let parts: Vec<&str> = text
        .split([',', '.', '!', '?', ':', '\n'])
        .map(|part| part.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|part| !part.is_empty())
        .collect();
    let alone = |word: &String, part: Option<&&str>| {
        part == Some(&word.as_str()) && !numeric(word) && !listed(OPENERS, word)
    };

    // At both ends a word is too much if nothing that was said is missing
    // without it. "Thanks" may become "thank you", one more than was lost.
    let idle = |start: usize, end: usize| {
        let rest = [&kept[..start], &kept[end..]].concat();
        lost_words(said, &rest).len() == lost.len()
    };
    let (Some(first), Some(last)) = (kept.first(), kept.last()) else {
        return false;
    };
    let front = match (0..said.len()).take_while(|i| lost.contains(i)).count() {
        0 if alone(first, parts.first()) => 1,
        lost => lost + 2,
    };
    let back = match (0..said.len())
        .rev()
        .take_while(|i| lost.contains(i))
        .count()
    {
        0 if alone(last, parts.last()) => 1,
        lost => lost + 2,
    };
    if (front < kept.len() && idle(0, front))
        || (back < kept.len() && idle(kept.len() - back, kept.len()))
    {
        return true;
    }

    // Anywhere else only words that were never said are certain to be new.
    let mut novel = novel_words(said, kept);
    novel.retain(|&i| !listed(OPENERS, &kept[i]));
    novel.chunk_by(|a, b| a + 1 == *b).any(|new| {
        let replaced = between(said, &lost, neighbours(kept, new));
        let last = new[new.len() - 1];
        new.len() > replaced + 1
            || (replaced == 0 && (last + 1 == kept.len() || parts.contains(&kept[last].as_str())))
    })
}

/// Positions of the input tokens that cannot be matched (consuming) against
/// the output token multiset. Duplicates in the input are matched only as many
/// times as they appear in the output, so a collapsed stutter ("the the" ->
/// "the") only costs the surplus copy. The last ones match first: a speaker who
/// starts over means the second version.
fn lost_words(in_tokens: &[String], out_tokens: &[String]) -> Vec<usize> {
    let mut available: HashMap<&str, usize> = HashMap::new();
    let mut spoken: HashMap<&str, usize> = HashMap::new();
    for t in in_tokens {
        *spoken.entry(t.as_str()).or_insert(0) += 1;
    }
    for t in out_tokens {
        *available.entry(t.as_str()).or_insert(0) += 1;
        // A joined word also accounts for its spoken parts: "parse_config"
        // for "parse config", "src/config.rs" for "src slash config dot rs".
        // One that was said like that accounts for itself only.
        if let Some(count @ 1..) = spoken.get_mut(t.as_str()) {
            *count -= 1;
            continue;
        }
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
    let mut lost = Vec::new();
    for (i, t) in in_tokens.iter().enumerate().rev() {
        match available.get_mut(t.as_str()) {
            Some(count) if *count > 0 => *count -= 1,
            _ => lost.push(i),
        }
    }
    lost.reverse();
    // "Web site" may become "website".
    let joined = |i: usize| match in_tokens.get(i..i + 2) {
        Some([a, b]) => available.contains_key(format!("{a}{b}").as_str()),
        _ => false,
    };
    lost.retain(|&i| !joined(i) && !(i > 0 && joined(i - 1)));
    lost
}

const HYPHENS: [char; 3] = ['-', '‐', '‑'];

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// `text` with one spelling for the values a cleanup may write differently:
/// "january fifteenth" and "January 15th", "fifteen thousand dollars" and
/// "$15,000", "5:30 p.m." and "5:30 PM". Only for comparing, never for
/// pasting. What is not recognized stays and has to match as it is.
fn written(text: &str, english: bool) -> String {
    let line = |line: &str| {
        let raw: Vec<&str> = line.split_whitespace().flat_map(open_compound).collect();
        let mut words = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let Some((value, used)) = value(&raw[i..], english) else {
                words.push(raw[i].to_owned());
                i += 1;
                continue;
            };
            // Keep the punctuation around the value.
            let last = raw[i + used - 1];
            let before = raw[i].split_once(literal(raw[i])).unwrap_or_default().0;
            let after = last.split_once(literal(last)).unwrap_or_default().1;
            words.push(format!("{before}{value}{after}"));
            i += used;
        }
        words.join(" ")
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n")
}

/// "a five-minute break" and "a 5-minute break" are both "a five minute
/// break". Other names with a figure ("GPT-4", "2-fix-login") stay whole.
fn open_compound(word: &str) -> Vec<&str> {
    let parts: Vec<&str> = word.split(HYPHENS).collect();
    let [first, rest @ ..] = parts.as_slice() else {
        return vec![word];
    };
    let first = literal(first).to_lowercase();
    let counted = if first.starts_with(char::is_alphabetic) {
        crate::devtext::number(&first).is_some()
    } else {
        numeric(&first) && rest.first().is_some_and(|w| unit(literal(w)).is_some())
    };
    let named = |w: &&str| literal(w).chars().all(char::is_alphabetic);
    if counted && rest.iter().all(named) {
        parts
    } else {
        vec![word]
    }
}

/// The value at the start of `raw`, and how many words it takes.
fn value(raw: &[&str], english: bool) -> Option<(String, usize)> {
    let words = phrase(raw);
    if let Some(date) = date(&words, raw) {
        return Some(date);
    }
    // "built in nineteen ninety eight", but not "in twenty twenty minute
    // blocks" and not the price "nineteen ninety nine".
    if matches!(words[0].as_str(), "in" | "since") {
        return year(&words[1..])
            .filter(|(_, used)| 1 + used == words.len())
            .map(|(year, used)| (format!("{} {year}", words[0]), 1 + used));
    }
    // "Between one hundred and two thousand" are two numbers, not 102,000.
    if words[0] == "between" {
        let and = |&i: &usize| words[i] == "and";
        return (2..words.len()).rev().filter(and).find_map(|and| {
            let (low, used) = amount(&words[1..and], english)?;
            let (high, len) = amount(&words[and + 1..], english)?;
            (1 + used == and).then(|| (format!("between {low} and {high}"), and + 1 + len))
        });
    }
    // "Room one twenty three" is no time.
    if listed(NUMBERED, &words[0]) {
        let (time, used) = spoken_number(&words[1..])?;
        let (hour, minutes) = time.split_once(':')?;
        return Some((format!("{} {hour}{minutes}", words[0]), 1 + used));
    }
    if let Some((n, used)) = ordinal(&words) {
        // "First" to "tenth" count the steps of a list, and "twenty second"
        // can be a duration.
        let spelled = words[0].starts_with(char::is_alphabetic);
        if !spelled || (n > 10 && words[used - 1] != "second") {
            return Some((format!("{n}th"), used));
        }
    }
    amount(&words, english)
}

/// The words up to the next punctuation mark. No value goes across one, except
/// for the comma before a year.
fn phrase(raw: &[&str]) -> Vec<String> {
    let mut words = Vec::new();
    // Longer than any value.
    for word in raw.iter().take(16) {
        let core = literal(word);
        if !words.is_empty() && !word.starts_with(core) {
            break;
        }
        words.push(core.to_lowercase());
        if core.is_empty() || !word.ends_with(core) {
            break;
        }
    }
    words
}

/// "january (the) fifteenth" or "(the) fifteenth of january", with or without
/// a year, and "january twenty twenty six".
fn date(words: &[String], raw: &[&str]) -> Option<(String, usize)> {
    let is = |i: usize, word: &str| usize::from(words.get(i).is_some_and(|w| w == word));
    let month = |i: usize| words.get(i).filter(|w| MONTHS.contains(&w.as_str()));
    let year_after = |used: usize| {
        if used == words.len() && raw[used - 1].ends_with(',') {
            year(&phrase(&raw[used..]))
        } else {
            year(&words[used..])
        }
    };
    let (name, day, used) = if let Some(name) = month(0) {
        let the = is(1, "the");
        if let Some((day, n)) = ordinal(&words[1 + the..]) {
            (name, day.into(), 1 + the + n)
        } else {
            // Without an ordinal only a year makes "march five" a day.
            match cardinal(&words[1..]) {
                Some((day @ 1..=31, n)) if year_after(1 + n).is_some() => (name, day, 1 + n),
                _ => (name, 0, 1),
            }
        }
    } else {
        let the = is(0, "the");
        let (day, n) = ordinal(&words[the..])?;
        let of = is(the + n, "of");
        (month(the + n + of)?, day.into(), the + n + of + 1)
    };
    let mut date = name.clone();
    if day > 0 {
        date.push_str(&format!(" {day}"));
    }
    match year_after(used) {
        Some((year, n)) => Some((format!("{date} {year}"), used + n)),
        None => (day > 0).then_some((date, used)),
    }
}

fn year(words: &[String]) -> Option<(u64, usize)> {
    let first = words.first()?;
    let century = match first.as_str() {
        "nineteen" => 1900,
        "twenty" => 2000,
        _ => 0,
    };
    let (year, used) = match below_hundred(&words[1..]) {
        Some((rest @ 10.., n)) if century > 0 => (century + rest, 1 + n),
        _ if first.len() == 4 => (first.parse().ok()?, 1),
        _ => cardinal(words)?,
    };
    (1900..2100).contains(&year).then_some((year, used))
}

/// "Fifteenth" or "15th", for the days of a month.
fn ordinal(words: &[String]) -> Option<(u32, usize)> {
    const ORDINALS: [&str; 20] = [
        "first",
        "second",
        "third",
        "fourth",
        "fifth",
        "sixth",
        "seventh",
        "eighth",
        "ninth",
        "tenth",
        "eleventh",
        "twelfth",
        "thirteenth",
        "fourteenth",
        "fifteenth",
        "sixteenth",
        "seventeenth",
        "eighteenth",
        "nineteenth",
        "twentieth",
    ];
    let spelled = |w: &String| ORDINALS.iter().position(|o| o == w).map(|n| n as u32 + 1);
    let first = words.first()?;
    let (n, used) = match first.as_str() {
        "thirtieth" => (30, 1),
        tens @ ("twenty" | "thirty") => {
            let ones = spelled(words.get(1)?).filter(|n| *n < 10)?;
            (ones + if tens == "twenty" { 20 } else { 30 }, 2)
        }
        _ => {
            let figure = ["st", "nd", "rd", "th"]
                .iter()
                .find_map(|suffix| first.strip_suffix(suffix)?.parse().ok());
            (spelled(first).or(figure)?, 1)
        }
    };
    (1..=31).contains(&n).then_some((n, used))
}

/// Money, a time or any other number, in words or in figures.
fn amount(words: &[String], english: bool) -> Option<(String, usize)> {
    let half_day = |w: &str| match w {
        "am" | "a.m" => Some(" am"),
        "pm" | "p.m" => Some(" pm"),
        _ => None,
    };
    let sign = match words.first()?.as_str() {
        "minus" | "negative" | "-" | "−" => "-",
        "plus" | "positive" | "+" => "+",
        _ => "",
    };
    let mut used = usize::from(!sign.is_empty());
    let mut currency = "";
    let mut half = "";
    let mut number = if let Some((number, n)) = spoken_number(&words[used..]) {
        used += n;
        number
    } else {
        let word = words.get(used)?.as_str();
        used += 1;
        let figure = word.trim_start_matches(['$', '€']);
        currency = &word[..word.len() - figure.len()];
        let figure = match figure.strip_suffix('€') {
            Some(rest) if currency.is_empty() => {
                currency = "€";
                rest
            }
            _ => figure,
        };
        let number = figure.trim_end_matches(|c: char| !c.is_ascii_digit());
        half = match &figure[number.len()..] {
            "" => "",
            suffix => half_day(suffix)?,
        };
        let digits = |c: char| c.is_ascii_digit() || matches!(c, '.' | ',' | ':');
        if !number.starts_with(|c: char| c.is_ascii_digit()) || !number.chars().all(digits) {
            return None;
        }
        number.to_owned()
    };
    while let Some(zeros) = words.get(used).and_then(|w| scale(w)) {
        let whole = number.bytes().all(|b| b.is_ascii_digit());
        let decimal = english_scale(&words[used]).is_some()
            && number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if !whole && !decimal {
            break;
        }
        number = scaled(&number, zeros);
        used += 1;
    }
    let next = words.get(used).map(String::as_str).unwrap_or_default();
    if let Some(named) = currency_name(next).filter(|c| currency.is_empty() || currency == *c) {
        currency = named;
        used += 1;
    } else if let (true, Some(name)) = (half.is_empty(), half_day(next)) {
        half = name;
        used += 1;
    }
    // A comma groups thousands in English. Elsewhere "1,234" is a fraction.
    if english || currency == "$" {
        let mut groups = number.split('.').next().unwrap_or_default().split(',');
        if groups.next().is_some_and(|g| g.len() <= 3) && groups.all(|g| g.len() == 3) {
            number = number.replace(',', "");
        }
    }
    if !half.is_empty() {
        number = number.trim_end_matches(":00").to_owned();
    }
    Some((format!("{sign}{currency}{number}{half}"), used))
}

fn currency_name(word: &str) -> Option<&'static str> {
    match word {
        "dollar" | "dollars" => Some("$"),
        "euro" | "euros" | "€" => Some("€"),
        _ => None,
    }
}

/// A number in English words: "one hundred twenty", "five thirty", "two point
/// zero five".
fn spoken_number(words: &[String]) -> Option<(String, usize)> {
    let (n, used) = cardinal(words)?;
    let rest = &words[used..];
    if let (1..=12, 1, Some((minutes @ 10..=59, len))) = (n, used, below_hundred(rest)) {
        // A time, but "five thirty minute calls" are five calls.
        let counts =
            |w: &String| unit(w).is_some() || scale(w).is_some() || currency_name(w).is_some();
        if !rest.get(len).is_some_and(counts) {
            return Some((format!("{n}:{minutes}"), 1 + len));
        }
    }
    if let Some(("point", decimals)) = rest.split_first().map(|(w, rest)| (w.as_str(), rest)) {
        let mut digits = String::new();
        let mut len = 0;
        while let Some((digit, taken)) = below_hundred(&decimals[len..]) {
            // "Point twenty five", or one digit after another.
            if digit >= 10 && len > 0 {
                break;
            }
            digits.push_str(&digit.to_string());
            len += taken;
            if digit >= 10 {
                break;
            }
        }
        if len > 0 {
            return Some((format!("{n}.{digits}"), used + 1 + len));
        }
    }
    Some((n.to_string(), used))
}

/// A whole number in English words. Stops where the next number starts, as in
/// "one hundred and two hundred".
fn cardinal(words: &[String]) -> Option<(u64, usize)> {
    let and = |i: usize| usize::from(words.get(i).is_some_and(|w| w == "and"));
    let scale_at = |i: usize| words.get(i).and_then(|w| english_scale(w));
    let hundreds = |from: usize| {
        let (mut n, len) = below_hundred(&words[from..])?;
        let mut end = from + len;
        if n > 0 && scale_at(end) == Some(2) {
            n *= 100;
            end += 1;
            let start = end + and(end);
            if let Some((rest @ 1.., len)) = below_hundred(&words[start..]) {
                if scale_at(start + len) != Some(2) {
                    n += rest;
                    end = start + len;
                }
            }
        }
        Some((n, end))
    };
    let (mut group, mut end) = hundreds(0)?;
    let mut total = 0;
    let mut smallest = usize::MAX;
    while let Some(zeros) = scale_at(end).filter(|z| group > 0 && (3..smallest).contains(z)) {
        total += group * 10u64.pow(zeros as u32);
        group = 0;
        smallest = zeros;
        end += 1;
        let start = end + and(end);
        let Some((next, next_end)) = hundreds(start) else {
            break;
        };
        let joined = match scale_at(next_end) {
            Some(z) => start == end && (3..zeros).contains(&z),
            None => start == end || next < 100,
        };
        if joined && next > 0 {
            group = next;
            end = next_end;
        }
    }
    Some((total + group, end))
}

fn below_hundred(words: &[String]) -> Option<(u64, usize)> {
    let word = |i: usize| {
        let word = words.get(i)?;
        let spelled = word.starts_with(char::is_alphabetic);
        crate::devtext::number(word).filter(|_| spelled)
    };
    let n = word(0)?;
    Some(match word(1) {
        Some(ones @ 1..=9) if n >= 20 && n % 10 == 0 => ((n + ones).into(), 2),
        _ => (n.into(), 1),
    })
}

/// `number` with `zeros` more places, on its digits, so nothing overflows:
/// 2.5 with six is 2500000.
fn scaled(number: &str, zeros: usize) -> String {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let mut digits = format!("{whole}{fraction}");
    if let Some(missing) = zeros.checked_sub(fraction.len()) {
        digits.push_str(&"0".repeat(missing));
    } else {
        digits.insert(whole.len() + zeros, '.');
    }
    digits
}

/// How many zeros a scale word adds.
fn scale(word: &str) -> Option<usize> {
    english_scale(word).or(match word {
        "sută" | "sute" => Some(2),
        "mie" | "mii" => Some(3),
        "milion" | "milioane" => Some(6),
        "miliard" | "miliarde" => Some(9),
        _ => None,
    })
}

fn english_scale(word: &str) -> Option<usize> {
    match word {
        "hundred" => Some(2),
        "thousand" => Some(3),
        "million" => Some(6),
        "billion" => Some(9),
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
        "mm" => "mm",
        "cm" => "cm",
        "m" | "meter" | "meters" | "metre" | "metres" | "mètre" | "mètres" | "metru" | "metri"
        | "metro" | "metros" => "m",
        "km" => "km",
        "inch" | "inches" => "inch",
        "ft" | "foot" | "feet" => "ft",
        "mile" | "miles" => "mile",
        "mg" => "mg",
        "g" | "gram" | "grams" | "gramm" | "gramme" | "grammes" | "grammi" | "grame" | "gramos"
        | "gramas" => "g",
        "kg" | "kilo" | "kilos" => "kg",
        "oz" | "ounce" | "ounces" => "oz",
        "ton" | "tons" | "tonne" | "tonnes" | "tone" => "ton",
        "ml" => "ml",
        "l" | "L" | "liter" | "liters" | "litre" | "litres" | "litru" | "litri" | "litro"
        | "litros" => "liter",
        "tsp" | "teaspoon" | "teaspoons" | "linguriță" | "lingurițe" => "tsp",
        "tbsp" | "tablespoon" | "tablespoons" | "lingură" | "linguri" => "tbsp",
        "cup" | "cups" => "cup",
        "pint" | "pints" => "pint",
        "gallon" | "gallons" => "gallon",
        // Pounds are missing because they can be money. Five of them still
        // cannot become five of a unit that is listed.
        _ => return metric(word),
    })
}

/// Most languages spell these alike: "Milligramm", "kilomètres", "centimetri".
fn metric(word: &str) -> Option<&'static str> {
    [
        ("mm", "millim milim"),
        (
            "cm",
            "centimet centimèt centimét centímet centymet zentimet",
        ),
        ("km", "kilom kilóm chilom quilóm quilôm"),
        ("mg", "millig milig"),
        ("kg", "kilog chilog quilog"),
        ("ml", "millil milil"),
    ]
    .into_iter()
    .find(|(_, stems)| stems.split(' ').any(|stem| word.starts_with(stem)))
    .map(|(unit, _)| unit)
}

fn rate(word: &str) -> Option<(&'static str, Option<&'static str>)> {
    let (amount, interval) = match word {
        "rps" | "RPS" => ("request", "s"),
        "fps" | "FPS" => ("frame", "s"),
        "wpm" | "WPM" => ("word", "min"),
        "mph" => ("mile", "h"),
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
            "o" | "un" | "unu" | "una" => "1",
            "doi" | "două" | "doua" => "2",
            "trei" => "3",
            "patru" => "4",
            "cinci" => "5",
            "șase" | "sase" => "6",
            "șapte" | "sapte" => "7",
            "opt" => "8",
            "nouă" | "noua" => "9",
            "zece" => "10",
            _ if numeric(amount) || scale(&lower).is_some() => amount,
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

// Compare quantities in order, each with its unit, rate or month. Both texts
// already went through `written`.
fn quantities<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    let figure = |w: &String| w.contains(char::is_numeric);
    let month = |w: &String| MONTHS.contains(&w.as_str());
    let mut words = words.map(str::to_lowercase).peekable();
    let mut result = Vec::new();
    while let Some(word) = words.next() {
        // "15 January" and "January 15" are the same day.
        let mut value = if figure(&word) {
            match words.next_if(month) {
                Some(name) => format!("{name} {word}"),
                None => word,
            }
        } else if let Some(day) = words.next_if(|w| month(&word) && figure(w)) {
            format!("{word} {day}")
        } else {
            // A sign or a scale without a figure ("a few thousand"), and the
            // spoken decimal of "point five percent".
            if scale(&word).is_some()
                || matches!(word.as_str(), "minus" | "negative" | "plus" | "positive")
                || (word == "point" && words.peek().is_some_and(figure))
            {
                result.push(word);
            }
            continue;
        };
        if words.next_if(|w| w == "am" || w == "dimineața").is_some() {
            value.push_str(" am");
        } else if words.next_if(|w| w == "pm" || w == "seara").is_some() {
            value.push_str(" pm");
        } else if let Some(name) = words.next_if(|w| unit(w) == Some(w)) {
            value.push(' ');
            value.push_str(&name);
        }
        while words.next_if(|w| w == "per").is_some() {
            value.push('/');
            if let Some(interval) = words.next_if(|w| unit(w).is_some()) {
                value.push_str(&interval);
            }
        }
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
        // "Dont" is also French, so it needs its English subject.
        let bare = word.strip_suffix("nt").filter(|aux| match *aux {
            "do" => tokens
                .last()
                .is_none_or(|w: &String| matches!(w.as_str(), "i" | "you" | "we" | "they")),
            "does" | "did" | "is" | "are" | "was" | "were" | "have" | "has" | "had" | "would"
            | "should" | "could" | "ca" | "wo" => true,
            _ => false,
        });
        if let Some(aux) = word
            .strip_suffix("n't")
            .or_else(|| word.strip_suffix("n’t"))
            .or(bare)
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
            .filter(|s| s.starts_with(['a', 'e', 'i', 'o', 'u', 'ă', 'î']))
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

    fn languages(codes: &[&str]) -> Languages {
        Languages::new(&codes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    }

    fn passes(input: &str, output: &str) -> bool {
        super::passes(input, output, &Languages::default())
    }

    #[test]
    fn faithful_cleanup_passes() {
        assert!(passes(
            "um so the the test starts now",
            "So the test starts now."
        ));
    }

    #[test]
    fn a_word_that_is_only_a_filler_or_a_stutter_in_english_may_not_go() {
        for (language, spoken, edited) in [
            ("de", "wir treffen uns um 14 uhr", "Wir treffen uns 14 Uhr."),
            (
                "de",
                "sie bittet um rückruf bis morgen",
                "Sie bittet Rückruf bis morgen.",
            ),
            (
                "de",
                "ich weiß dass er morgen kommt",
                "Ich weiß, dass morgen kommt.",
            ),
            (
                "pt",
                "ele quer comprar um carro novo",
                "Ele quer comprar carro novo.",
            ),
            (
                "da",
                "mødet er flyttet til fredag",
                "Mødet flyttet til fredag.",
            ),
            (
                "da",
                "Er mødet flyttet til fredag?",
                "Mødet flyttet til fredag?",
            ),
            ("nl", "ik denk er morgen aan", "Ik denk morgen aan."),
            ("da", "kommer I i morgen", "Kommer I morgen?"),
            (
                "en",
                "uh huh i can send them the report today",
                "Huh, I can send them the report today.",
            ),
            (
                "de",
                "wir ziehen um um geld zu sparen",
                "Wir ziehen um Geld zu sparen.",
            ),
            (
                "sv",
                "jag ringer er i morgon bitti",
                "Jag ringer i morgon bitti.",
            ),
        ] {
            for chosen in [&[language][..], &["en", language], &[]] {
                let chosen = languages(chosen);
                assert!(!super::passes(spoken, edited, &chosen), "{edited}");
            }
        }
        for (spoken, edited) in [
            ("um i think er we should go", "I think we should go."),
            ("can you um send it er today", "Can you send it today?"),
        ] {
            for chosen in [&["en"][..], &["en", "de", "da"], &["ro"], &[]] {
                assert!(
                    super::passes(spoken, edited, &languages(chosen)),
                    "{edited}"
                );
            }
        }
        assert!(super::passes(
            "wir ziehen um um geld zu sparen",
            "Wir ziehen um, um Geld zu sparen.",
            &languages(&["de"]),
        ));
        // What was taken back may still go.
        assert!(super::passes(
            "wir treffen uns um drei ich meine um vier",
            "Wir treffen uns um vier.",
            &languages(&["de"]),
        ));
    }

    #[test]
    fn a_filler_that_the_rules_kept_only_in_doubt_may_go() {
        for (spoken, edited) in [
            ("cloud um storage is cheap", "Cloud storage is cheap."),
            ("deploy um tomorrow", "Deploy tomorrow."),
            ("send it er tomorrow", "Send it tomorrow."),
            ("create a a new branch today", "Create a new branch today."),
            (
                "hi mark the contract is ready. legal um signed off yesterday. send me your comments by friday",
                "Hi Mark, the contract is ready. Legal signed off yesterday. Send me your comments by Friday.",
            ),
        ] {
            for chosen in [&["en"][..], &["en", "de"], &["en", "pt", "fr", "da"], &[]] {
                assert!(
                    super::passes(spoken, edited, &languages(chosen)),
                    "{chosen:?} {edited}"
                );
            }
        }
        // Nothing here is English, or a word next to it shows the language.
        for (language, spoken, edited) in [
            ("de", "er bat um hilfe", "Er bat Hilfe."),
            ("de", "treffen um drei today", "Treffen drei today."),
            ("de", "meeting ist um three", "Meeting ist three."),
            ("pt", "comprei um carro", "Comprei carro."),
            ("pt", "tenho um meeting today", "Tenho meeting today."),
        ] {
            for chosen in [&[language][..], &["en", language], &[]] {
                assert!(
                    !super::passes(spoken, edited, &languages(chosen)),
                    "{chosen:?} {edited}"
                );
            }
        }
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
    fn keeps_the_negation_in_every_offered_language() {
        for (spoken, reversed) in [
            (
                "nobody approved the change",
                "Somebody approved the change.",
            ),
            ("none of the tests passed", "Some of the tests passed."),
            ("neither of them agreed", "Either of them agreed."),
            ("nothing is wrong with it", "Something is wrong with it."),
            ("the build hardly works", "The build works."),
            (
                "nimeni nu a semnat contractul",
                "Cineva a semnat contractul.",
            ),
            ("n-avem timp de asta", "Avem timp de asta."),
            ("nicio problemă cu factura", "O problemă cu factura."),
            ("ich habe das nicht gesagt", "Ich habe das gesagt."),
            ("ich habe keine zeit am montag", "Ich habe Zeit am Montag."),
            ("je ne suis pas d'accord", "Je suis d'accord."),
            ("je n'ai rien signé hier", "J'ai signé hier."),
            ("nunca firmé el contrato", "Firmé el contrato."),
            ("no hay ningún problema", "Hay un problema."),
            ("non ho firmato il contratto", "Ho firmato il contratto."),
            ("non c'è niente da fare", "C'è da fare."),
            ("eu não assinei o contrato", "Eu assinei o contrato."),
            ("ninguém assinou o contrato", "Alguém assinou o contrato."),
            ("nie podpisałem umowy", "Podpisałem umowy."),
            ("ik heb het niet getekend", "Ik heb het getekend."),
            ("we hebben geen tijd", "We hebben tijd."),
            ("jag har inte skrivit på", "Jag har skrivit på."),
            ("jeg har ikke skrevet under", "Jeg har skrevet under."),
            ("en ole samaa mieltä ei käy", "Ole samaa mieltä käy."),
            ("nem írtam alá a szerződést", "Írtam alá a szerződést."),
            ("není to hotové", "Je to hotové."),
            ("nie je to hotové", "Je to hotové."),
            ("nisem podpisal pogodbe", "Sem podpisal pogodbe."),
            ("nisam potpisao ugovor", "Sam potpisao ugovor."),
            ("nema problema s računom", "Ima problema s računom."),
            ("не съм подписал договора", "Съм подписал договора."),
            ("я не подписал договор", "Я подписал договор."),
            ("я не підписав договір", "Я підписав договір."),
            ("δεν υπέγραψα τη σύμβαση", "Υπέγραψα τη σύμβαση."),
            ("ma see pole valmis", "Ma see on valmis."),
            ("tas nav gatavs", "Tas ir gatavs."),
            ("tai nėra paruošta", "Tai yra paruošta."),
            ("dan mhux lest", "Dan lest."),
            ("ma nistax niġi", "Nista niġi."),
            // Long enough that two lost words alone would pass.
            (
                "у меня нету сегодня времени на эту встречу в офисе",
                "У меня есть сегодня время на эту встречу в офисе.",
            ),
            (
                "ő sose jön el időben a hétfői megbeszélésre az irodába",
                "Ő mindig jön el időben a hétfői megbeszélésre az irodába.",
            ),
            (
                "nemmeno anna viene alla riunione di domani mattina in ufficio",
                "Anche Anna viene alla riunione di domani mattina in ufficio.",
            ),
            (
                "en ole samaa mieltä tästä asiasta",
                "Olen samaa mieltä tästä asiasta.",
            ),
            (
                "enkä tiedä vielä milloin juna lähtee huomenna helsinkiin",
                "Tiedän vielä, milloin juna lähtee huomenna Helsinkiin.",
            ),
        ] {
            assert!(!passes(spoken, reversed), "{spoken} -> {reversed}");
            assert!(!passes(reversed, spoken), "{reversed} -> {spoken}");
        }
    }

    #[test]
    fn a_reversal_hidden_in_the_verb_or_a_prefix_fails() {
        for (spoken, reversed) in [
            ("nesouhlasím s touto cenou", "Souhlasím s touto cenou."),
            ("neviem kedy prídeme domov", "Viem, kedy prídeme domov."),
            ("nesutinku su šia kaina", "Sutinku su šia kaina."),
            ("es nepiekrītu šai cenai", "Es piekrītu šai cenai."),
            (
                "the patient is unable to walk",
                "The patient is able to walk.",
            ),
            ("the contract is invalid", "The contract is valid."),
            ("the form is incomplete", "The form is complete."),
            ("please disconnect the server", "Please connect the server."),
            ("the ticket is non-refundable", "The ticket is refundable."),
            (
                "contractul este nevalabil acum",
                "Contractul este valabil acum.",
            ),
            ("der vertrag ist ungültig", "Der Vertrag ist gültig."),
            ("det er umuligt", "Det er muligt."),
            ("det är omöjligt", "Det är möjligt."),
            ("это бесполезно", "Это полезно."),
            ("er hat das missverstanden", "Er hat das verstanden."),
            ("le client est mécontent", "Le client est content."),
            ("asia on epäselvä", "Asia on selvä."),
            ("see on ebaselge", "See on selge."),
            ("enable the firewall today", "Disable the firewall today."),
        ] {
            assert!(!passes(spoken, reversed), "{spoken} -> {reversed}");
            assert!(!passes(reversed, spoken), "{reversed} -> {spoken}");
        }
    }

    #[test]
    fn two_negations_together_are_normal_in_many_languages() {
        for (spoken, edited, halved) in [
            (
                "nu am nimic de spus",
                "Nu am nimic de spus.",
                "Am nimic de spus.",
            ),
            (
                "no tengo nada que decir",
                "No tengo nada que decir.",
                "Tengo nada que decir.",
            ),
            (
                "je n'ai pas le temps",
                "Je n'ai pas le temps.",
                "J'ai le temps.",
            ),
            ("nic nie mam", "Nic nie mam.", "Nic mam."),
            ("não tenho nada", "Não tenho nada.", "Tenho nada."),
            ("nikdo nic neřekl", "Nikdo nic neřekl.", "Nikdo neřekl."),
        ] {
            assert!(passes(spoken, edited), "{spoken} -> {edited}");
            assert!(!passes(spoken, halved), "{spoken} -> {halved}");
        }
    }

    #[test]
    fn a_word_that_only_looks_like_a_negation_can_be_polished() {
        for (spoken, edited) in [
            (
                "um another note for the notice board",
                "Another note for the notice board.",
            ),
            (
                "numai un minut și numărul e gata",
                "Numai un minut și numărul e gata.",
            ),
            (
                "ne vedem mâine la birou, gen, pe la prânz",
                "Ne vedem mâine la birou pe la prânz.",
            ),
            (
                "ei au plecat, gen, acum doi ani",
                "Ei au plecat acum doi ani.",
            ),
            (
                "meine nichte kommt am, am montag",
                "Meine Nichte kommt am Montag.",
            ),
            (
                "wait till friday to install it",
                "Wait until Friday to install it.",
            ),
            (
                "log in to the app and check it",
                "Log into the app and check it.",
            ),
            ("melk en eieren en brood", "Melk, eieren en brood."),
            // German "er" is not the English hesitation.
            ("Er, äh, kann nicht kommen.", "Er kann nicht kommen."),
            (
                "klick auf neu um es ohne fehler zu laden",
                "Klick auf „Neu“, um es ohne Fehler zu laden.",
            ),
            ("la nonna arriva, um, domani", "La nonna arriva domani."),
            (
                "w niedzielę jedziemy, um, do domu",
                "W niedzielę jedziemy do domu.",
            ),
            (
                "the the invoice is included in the inbox",
                "The invoice is included in the inbox.",
            ),
        ] {
            assert!(passes(spoken, edited), "{spoken} -> {edited}");
        }
    }

    #[test]
    fn no_wait_is_a_correction_only_when_the_words_before_it_go() {
        assert!(passes(
            "send it to anna wait no to maria",
            "Send it to Maria."
        ));
        assert!(passes(
            "Send it to Anna, no, wait, to Maria.",
            "Send it to Maria."
        ));
        for (spoken, edited) in [
            ("there is no wait time today", "There is wait time today."),
            ("there is no wait time today", "There is time today."),
            (
                "there is no wait at the clinic",
                "There is a wait at the clinic.",
            ),
            (
                "please wait no longer than that",
                "Please wait longer than that.",
            ),
            ("tell him to wait no calls today", "Tell him calls today."),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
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
        assert!(!passes("comma", ","));
        assert!(!passes("question mark", "?"));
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
    fn another_unit_fails() {
        for (spoken, edited) in [
            ("take 50 mg twice a day", "Take 50 g twice a day."),
            (
                "take fifty milligrams twice a day",
                "Take 50 grams twice a day.",
            ),
            ("add two tablespoons of salt", "Add 2 teaspoons of salt."),
            ("it weighs five kilograms", "It weighs 5 pounds."),
            ("the board is six inches wide", "The board is 6 feet wide."),
            ("fill it with twenty liters", "Fill it with 20 gallons."),
            (
                "ia 50 de miligrame de două ori pe zi",
                "Ia 50 de grame de două ori pe zi.",
            ),
            ("pune 3 linguri de zahăr", "Pune 3 lingurițe de zahăr."),
            (
                "nimm 50 milligramm zweimal am tag",
                "Nimm 50 Gramm zweimal am Tag.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        for (spoken, edited) in [
            (
                "take fifty milligrams twice a day",
                "Take 50 mg twice a day.",
            ),
            ("run three kilometres every day", "Run 3 km every day."),
            ("the limit is sixty miles per hour", "The limit is 60 mph."),
            ("it weighs fifty pounds", "It weighs 50 lb."),
            (
                "nimm 50 milligramm zweimal am tag",
                "Nimm 50 mg zweimal am Tag.",
            ),
        ] {
            assert!(passes(spoken, edited), "{spoken} -> {edited}");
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
            (
                "two hundred and fifty thousand people came",
                "200 and 50,000 people came.",
            ),
            (
                "between one hundred and two thousand people came",
                "Between 102,000 people came.",
            ),
            (
                "please go to room one twenty three",
                "Please go to room 1:23.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        for (spoken, written) in [
            (
                "two hundred and fifty thousand people came",
                "250,000 people came.",
            ),
            (
                "between one hundred and two thousand people came",
                "Between 100 and 2,000 people came.",
            ),
            (
                "between one hundred and fifty and two hundred people came",
                "Between 150 and 200 people came.",
            ),
            (
                "please go to room one twenty three",
                "Please go to room 123.",
            ),
            (
                "please come to room five at three thirty",
                "Please come to room 5 at 3:30.",
            ),
        ] {
            assert!(passes(spoken, written), "{spoken} -> {written}");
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
    fn words_in_another_order_fail() {
        for (spoken, edited) in [
            ("is the server running", "Yes, the server is running."),
            (
                "can you send me the report by friday",
                "You can send me the report by Friday.",
            ),
            (
                "können wir das fenster aufmachen",
                "Wir können das Fenster aufmachen.",
            ),
            ("anna owes bob money", "Bob owes Anna money."),
            (
                "anna owes bob money and bob owes carl money",
                "Bob owes Anna money and Bob owes Carl money.",
            ),
            (
                "mută fișierele de pe laptop pe server înainte de prânz",
                "Mută fișierele de pe server pe laptop înainte de prânz.",
            ),
            (
                "from june to july we are closed",
                "From July to June we are closed.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
        assert!(passes(
            "the review is on 15 January",
            "The review is on January 15."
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
    fn a_short_dictation_cannot_lose_a_clause() {
        for (spoken, edited) in [
            (
                "i sent the invoice to the client yesterday and copied the accountant on it",
                "I sent the invoice to the client yesterday.",
            ),
            (
                "send the invoice to the client and copy the accountant on it",
                "Send the invoice to the client.",
            ),
            (
                "i'm going to anna's place tonight and then to the airport",
                "I'm going to Anna's place tonight.",
            ),
            (
                "send the report to anna and bob",
                "Send the report to Anna.",
            ),
            ("book the room and tell anna", "Book the room."),
            ("call mom tomorrow", "Call mom."),
            ("call mom", "Call."),
            (
                "buy milk eggs bread and butter",
                "Buy milk, eggs, and bread.",
            ),
            (
                "please send the invoice to the big client tomorrow",
                "Please send the invoice to the big client.",
            ),
            (
                "tell anna i said hi and tell bob i said hi",
                "Tell Anna I said hi.",
            ),
            (
                "the tests pass on linux but fail on windows",
                "The tests pass on Linux.",
            ),
            (
                "sorry i sent the invoice to the client and copied the accountant",
                "I sent the invoice to the client.",
            ),
            (
                "send it to anna i mean maria and call the plumber",
                "Send it to Maria.",
            ),
            (
                "send the invoice to anna and call the plumber on monday no wait tuesday",
                "Send the invoice to Anna on Tuesday.",
            ),
            ("send it to anna tomorrow period", "Send it to Anna."),
            ("call anna and tell her what i mean", "Call Anna."),
            ("tell me if you know the answer", "Tell me the answer."),
            (
                "i'm so sorry i forgot to call you back yesterday",
                "I forgot to call you back yesterday.",
            ),
            // An item and a clause that look like a false start.
            (
                "please send the report the invoice and the contract",
                "Please send the invoice and the contract.",
            ),
            ("i called mom i called dad", "I called dad."),
            (
                "take vitamin a vitamin d and zinc",
                "Take vitamin D and zinc.",
            ),
            (
                "write down what we have what we need and what we can buy",
                "Write down what we need and what we can buy.",
            ),
            ("should we cancel the order", "Cancel the order."),
            ("maria pays daniel daniel pays maria", "Maria pays Daniel."),
            (
                "trimite factura clientului și sună contabilul",
                "Trimite factura clientului.",
            ),
            (
                "ruf den kunden an und schick die rechnung",
                "Ruf den Kunden an.",
            ),
            (
                "envoie la facture au client et appelle le comptable",
                "Envoie la facture au client.",
            ),
            (
                "manda la factura al cliente y llama al contador",
                "Manda la factura al cliente.",
            ),
            (
                "manda la fattura al cliente e chiama il contabile",
                "Manda la fattura al cliente.",
            ),
            (
                "liga para o cliente e envia a fatura",
                "Liga para o cliente.",
            ),
            // The end is gone even if its last word is also said before.
            (
                "do you know when the next train to the city starts thank you",
                "Do you know when the next train to the city starts?",
            ),
            // "Um" is a word here, not what replaced the end.
            (
                "coloca o texto dentro de um quadrado",
                "Coloca o texto dentro de um.",
            ),
            (
                "drück den knopf um das licht einzuschalten",
                "Drück den Knopf, um.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
    }

    #[test]
    fn a_long_dictation_cannot_lose_a_sentence() {
        for (spoken, edited) in [
            (
                "The plumber comes on Tuesday. Please feed the cat. He will need about two hours \
                 and the key is under the mat.",
                "The plumber comes on Tuesday. He will need about two hours and the key is under \
                 the mat.",
            ),
            (
                "The build is green again. I moved the config to the server folder. Remember to \
                 rotate the keys. After that we can start the release and tell the support team \
                 about the new version.",
                "The build is green again. I moved the config to the server folder. After that we \
                 can start the release and tell the support team about the new version.",
            ),
            (
                "Am verificat cifrele și arată bine. Sună te rog instalatorul. Apoi spune-mi când \
                 ne putem vedea ca să vorbim despre contract și despre chirie.",
                "Am verificat cifrele și arată bine. Apoi spune-mi când ne putem vedea ca să \
                 vorbim despre contract și despre chirie.",
            ),
        ] {
            assert!(!passes(spoken, edited), "{spoken} -> {edited}");
        }
    }

    #[test]
    fn a_correction_followed_the_wrong_way_fails() {
        for (spoken, right, wrong) in [
            // The "i" in "i'd" does not stand for the one in "i mean".
            (
                "i'd like to invite anna i mean maria to the party on saturday",
                "I'd like to invite Maria to the party on Saturday.",
                "I'd like to invite Anna to the party on Saturday.",
            ),
            (
                "send it by thursday i mean friday to the whole team",
                "Send it by Friday to the whole team.",
                "Send it by Thursday to the whole team.",
            ),
            (
                "please move the demo to the big room sorry the small room because the projector works",
                "Please move the demo to the small room because the projector works.",
                "Please move the demo to the big room because the projector works.",
            ),
            (
                "trimite raportul lui ion adică lui dan până mâine dimineață",
                "Trimite raportul lui Dan până mâine dimineață.",
                "Trimite raportul lui Ion până mâine dimineață.",
            ),
            (
                "schick den bericht bitte an anna ich meine an maria bis morgen früh um acht",
                "Schick den Bericht bitte an Maria bis morgen früh um acht.",
                "Schick den Bericht bitte an Anna bis morgen früh um acht.",
            ),
            (
                "envoie le rapport à anna je veux dire à marie avant demain matin",
                "Envoie le rapport à Marie avant demain matin.",
                "Envoie le rapport à Anna avant demain matin.",
            ),
            (
                "envía el informe a ana quiero decir a maría antes de mañana por la mañana",
                "Envía el informe a María antes de mañana por la mañana.",
                "Envía el informe a Ana antes de mañana por la mañana.",
            ),
            (
                "manda il rapporto ad anna cioè a maria entro domani mattina per favore",
                "Manda il rapporto a Maria entro domani mattina, per favore.",
                "Manda il rapporto ad Anna entro domani mattina, per favore.",
            ),
            (
                "manda o relatório para a ana quer dizer para a maria até amanhã de manhã",
                "Manda o relatório para a Maria até amanhã de manhã.",
                "Manda o relatório para a Ana até amanhã de manhã.",
            ),
            // The right name is also said elsewhere.
            (
                "send it to anna i mean maria and then tell maria where the keys are",
                "Send it to Maria and then tell Maria where the keys are.",
                "Send it to Anna and then tell Maria where the keys are.",
            ),
            (
                "maria called and i will call anna i mean maria tomorrow",
                "Maria called and I will call Maria tomorrow.",
                "Maria called and I will call Anna tomorrow.",
            ),
            // A filler before the correction.
            (
                "we should paint the kitchen i mean you know the bathroom before the guests arrive",
                "We should paint the bathroom before the guests arrive.",
                "We should paint the kitchen before the guests arrive.",
            ),
            (
                "we could do it on monday i mean well on tuesday if the weather is good",
                "We could do it on Tuesday if the weather is good.",
                "We could do it on Monday if the weather is good.",
            ),
            // The recognizer started a sentence with the aside.
            (
                "Send it by Thursday. I mean, Friday to the whole team.",
                "Send it by Friday to the whole team.",
                "Send it by Thursday to the whole team.",
            ),
            // More of the sentence is said again.
            (
                "tell him the train leaves at the north exit sorry at the south exit of the station",
                "Tell him the train leaves at the south exit of the station.",
                "Tell him the train leaves at the north exit of the station.",
            ),
            // Neither version stays.
            (
                "please book the train to cluj i mean brașov and the hotel for two nights",
                "Please book the train to Brașov and the hotel for two nights.",
                "Please book the train and the hotel for two nights.",
            ),
            (
                "ask tom if it actually works and call me back",
                "Ask Tom if it works and call me back.",
                "Ask Tom and call me back.",
            ),
        ] {
            assert!(passes(spoken, right), "{spoken} -> {right}");
            assert!(!passes(spoken, wrong), "{spoken} -> {wrong}");
        }
    }

    #[test]
    fn shortening_that_the_speaker_asked_for_passes() {
        for (spoken, edited) in [
            // Lists and repeated sentences.
            ("buy milk buy eggs buy bread", "Buy milk, eggs, and bread."),
            (
                "please send it to anna and to bob and to carol",
                "Please send it to Anna, Bob, and Carol.",
            ),
            (
                "please send me the report please send me the report",
                "Please send me the report.",
            ),
            (
                "send the report send the report today",
                "Send the report today.",
            ),
            (
                "first open it second sign it third scan it fourth send it fifth file it sixth close it",
                "1. Open it\n2. Sign it\n3. Scan it\n4. Send it\n5. File it\n6. Close it",
            ),
            // Openers and single words.
            ("okay so the meeting is at noon", "The meeting is at noon."),
            ("okay thanks", "Thanks."),
            ("i think that the report is ready", "I think the report is ready."),
            ("deci trimite raportul", "Trimite raportul."),
            ("also ruf mich an", "Ruf mich an."),
            ("check the web site", "Check the website."),
            // Spoken punctuation.
            ("send it today period", "Send it today."),
            ("trimite raportul azi punct", "Trimite raportul azi."),
            (
                "hi anna comma new line thanks for the report period new line best comma new line dan",
                "Hi Anna,\nThanks for the report.\nBest,\nDan",
            ),
            // The last word only looks like spoken punctuation.
            ("yeah i think that's the point", "I think that's the point."),
            ("so what's your question", "What's your question?"),
            ("bueno ese es el punto period", "Ese es el punto."),
            // Long sentences that are broken up.
            (
                "so we meet at my place at nine and then we drive to the lake and tom brings his \
                 grill and i bring the tent and then in the afternoon we can rent a boat if the \
                 weather is good",
                "We meet at my place at nine and then we drive to the lake. Tom brings his grill. \
                 I bring the tent. In the afternoon we can rent a boat if the weather is good.",
            ),
            (
                "ich finde eigentlich die erste variante besser weil die irgendwie klarer ist und \
                 man halt sofort sieht worum es geht also vielleicht können wir ja morgen kurz \
                 darüber reden",
                "Ich finde die erste Variante besser, weil die klarer ist und man sofort sieht, \
                 worum es geht. Vielleicht können wir morgen kurz darüber reden.",
            ),
            // Corrections.
            ("send it to anna i mean maria", "Send it to Maria."),
            (
                "i will send it to anna i mean maria",
                "I will send it to Maria.",
            ),
            ("tomorrow i am busy i mean free", "Tomorrow I am free."),
            (
                "email john scratch that email peter about the contract",
                "Email Peter about the contract.",
            ),
            (
                "trimite-i lui ion adică lui dan raportul",
                "Trimite-i lui Dan raportul.",
            ),
            (
                "schick es an anna ich meine an maria",
                "Schick es an Maria.",
            ),
            (
                "wir treffen uns am montag ich meine am dienstag im büro",
                "Wir treffen uns am Dienstag im Büro.",
            ),
            (
                "send it to anna i mean maria by thursday no wait friday",
                "Send it to Maria by Friday.",
            ),
            // Fillers and false starts.
            (
                "can you send me you know the file",
                "Can you send me the file?",
            ),
            (
                "the demo was like you know pretty solid",
                "The demo was pretty solid.",
            ),
            (
                "show all the shapes like the shapes you've created",
                "Show all the shapes you've created.",
            ),
            (
                "can we can you send me the file",
                "Can you send me the file?",
            ),
            (
                "je veux je voudrais réserver une table",
                "Je voudrais réserver une table.",
            ),
            // The last word may be fixed, not lost.
            ("did you get the adress", "Did you get the address?"),
            ("their going home", "They're going home."),
        ] {
            assert!(passes(spoken, edited), "{spoken} -> {edited}");
        }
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
    fn a_label_or_a_closing_that_nobody_said_fails() {
        for (spoken, cleaned) in [
            (
                "please send the report to anna today",
                "Please send the report to Anna today.",
            ),
            (
                "so could you send me the updated version of the contract before the end of the day \
                 i have to be sure that it is right and let the bank know by friday",
                "Could you send me the updated version of the contract before the end of the day? \
                 I have to be sure that it is right and let the bank know by Friday.",
            ),
        ] {
            assert!(passes(spoken, cleaned), "{cleaned}");
            for label in [
                "Here is the cleaned transcript:\n",
                "Here's the text: ",
                "Transcript: ",
                "Dear Anna, ",
                "Sure! ",
                "Voici le texte corrigé :\n",
            ] {
                let labelled = format!("{label}{cleaned}");
                assert!(!passes(spoken, &labelled), "{labelled}");
            }
            for closing in [
                " Thank you.",
                " Danke!",
                " Let me know.",
                "\n\nBest regards,\nAnna",
                " Let me know if you have any questions.",
            ] {
                let closed = format!("{cleaned}{closing}");
                assert!(!passes(spoken, &closed), "{closed}");
            }
        }
        // The same between two sentences.
        let spoken = "the plumber comes on tuesday he will need about two hours \
                      please leave the key under the mat before you go to work";
        for (added, faithful) in [("", true), ("Thanks a lot. ", false), ("Notes:\n", false)] {
            let cleaned = format!(
                "The plumber comes on Tuesday. He will need about two hours. \
                 {added}Please leave the key under the mat before you go to work."
            );
            assert_eq!(passes(spoken, &cleaned), faithful, "{cleaned}");
        }
    }

    #[test]
    fn small_words_that_were_missing_pass() {
        for (spoken, cleaned) in [
            (
                "meeting is at noon tomorrow",
                "The meeting is at noon tomorrow.",
            ),
            (
                "been thinking about your offer and i like it",
                "I've been thinking about your offer and I like it.",
            ),
            (
                "thanks for the update i'll have a look",
                "Thank you for the update. I'll have a look.",
            ),
            (
                "please call the shop about the lamp thanks",
                "Please call the shop about the lamp. Thank you.",
            ),
            (
                "gibts noch kaffee in der küche",
                "Gibt es noch Kaffee in der Küche?",
            ),
            ("okay so let's start", "OK, so let's start."),
            ("the code is on my git hub", "The code is on my GitHub."),
            (
                "the folder is called user dash data",
                "The folder is called user-data.",
            ),
        ] {
            assert!(passes(spoken, cleaned), "{spoken} -> {cleaned}");
        }
    }

    #[test]
    fn paraphrase_drift_fails() {
        assert!(!passes(
            "yeah lets refactor the login handler",
            "I want to completely rewrite the entire authentication subsystem from scratch"
        ));
    }
}
