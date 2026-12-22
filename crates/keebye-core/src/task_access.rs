//! Whether a spoken task only asks, so that the card starts it read-only.
//!
//! A wrong "read-only" costs one click on the card. An agent that may edit
//! after "just tell me" can cost files. So [`only_asks`] wants proof that a
//! change is asked for and takes everything else for a question, like every
//! language it has no words for. It goes by words, not by what they mean, and
//! is wrong now and then: the person has to look at the access before starting.
//!
//! The proof is a part of a sentence that starts, after openings like "please",
//! with a verb for a change and names what to change: "fix the login", "delete
//! them", "add dark mode".
//!
//! - "Update emails go to spam" and "change rien" name nothing. Most verbs want
//!   "the", "it" or the like after them.
//! - "Write a test" and "I need a button" are about a part of the project,
//!   "write a summary" is about a text.
//! - After "how", "where" or "that" only "fix it" counts: "find where we create
//!   and delete the sessions".
//! - After "explain the parser", "add an example" is about the answer.
//! - A question asks, up to a polite "can you …" in it, and takes back what was
//!   said before it. So does "tell me why" after "rename a folder and the import
//!   breaks".
//! - Quoted and pasted words are not the person's own.
//!
//! Words that forbid a change, put it off or take it back outweigh the proof:
//! "don't touch the code", "wait for my answer", "scratch that". "Don't touch
//! the tests" names one thing and only limits the change.

// Lists of words are separated by spaces, lists of phrases by commas.

/// Verbs that change what is there, so "the", "it" or "all" follows.
const CHANGES: &str = "adjust align allow apply bump cache change clean clear commit compress \
    convert correct decrease delete disable document drop edit enable extend extract finish \
    handle hide hook improve increase install integrate lock merge migrate modify move optimise \
    optimize patch port prevent pull push redesign reduce refactor remove rename reorganise \
    reorganize repair replace resolve restore restructure revert rework rewrite rip round save \
    set shrink simplify solve sort speed split strip swap switch throw tidy turn undo update \
    upgrade wire";

/// Verbs that bring something in, so "a" may follow as well.
const ADDS: &str = "add append fix implement insert introduce";

/// Verbs that make something new, be it a test or a summary.
const MAKES: &str = "build create generate make put write";

/// More verbs that a sentence can forbid.
const TOUCHES: &str = "alter begin do start touch";

/// Verbs that mend what the sentence is about.
const MENDS: &str = "correct fix patch repair resolve solve";

/// Parts of a project. Anything else that is made is something to read.
const PARTS: &str = "branch button card changelog class component config docs documentation \
    endpoint field file files folder form function menu migration module page pr readme request \
    screen script section test tests types";

/// Things to read. Improving one may be about the answer or a pasted text.
const TEXTS: &str = "answer email essay explanation grammar letter mail paragraph poem reply \
    sentence summary wording";

/// Words for the project as a whole.
const PROJECT: &str = "anything app code codebase everything file files it line lines \
    program project repo repository site stuff them thing things website";

/// Words that point at something.
const THE: &str = "all any both each every everything it its my one our that the their them \
    these this those what whatever";

/// What only a request opens with. One can start there without a pause: "the
/// links are broken can you repair them". "Would you merge this?" wants an
/// opinion.
const POLITE: &str = "please, kindly, can you, could you, will you, can we, could we, \
    would you mind, would you please, do you mind, mind, any chance you could, \
    do you think you could, great if you could, maybe you could, perhaps you could, go ahead, \
    go in, go on, feel free to, you can";

/// Other words before the request itself.
const OPENINGS: &str = "i want you to, i need you to, i'd like you to, i would like you to, \
    help me to, help me, try to, let's, lets, also, just, only, now, then, first, quickly, \
    actually, ok, okay, yes, hey, hi, hello, um, uh, if not, if so";

/// First words of a sentence that asks, with or without a question mark.
const ASKS: &str = "any are can could did do does has how is should was were what what's whats \
    where which who whose why will would";

/// First words of a part that wants to be told something.
const TELLS: &str = "compare count describe draft estimate explain give list outline print \
    propose report show sketch suggest summarise summarize teach tell understand walk";

/// First words of a part that wants something looked into.
const LOOKS: &str = "figure find investigate look";

/// First words of an instruction that a request may follow: "check the tests
/// and update the docs", but not "the workers fetch and update the jobs".
const STEPS: &str = "check find go have look open read review run search take test use";

/// Words after which a sentence is about something else.
const WONDERS: &str = "how if that what when where whether which who why";

/// What puts a change off, takes it back or keeps it out of the files.
const HOLDS: &str = "actually no, after i've, approval, approve, approved, ask first, \
    before anything, before you, can wait, cancel that, check with me, do it myself, dry run, \
    eventually, first give me, first show me, first tell me, frozen, hold off, hypothetically, \
    i confirm, i give you, i say so, i tell you, ignore that, in theory, in your head, \
    just a question, let me check, let me look, let me see, me before, me first, my permission, \
    never mind, no wait, not now, not right now, not yet, off limits, on hold, on paper, \
    once i've, only a question, or rather, plan first, postponed, scratch that, second thought, \
    second thoughts, thought experiment, until i, until i've, wait for me, wait for my";

/// Whether the words leave it open, or rule out, that files should change.
pub fn only_asks(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    if holds_back(&words(&lower)) {
        return true;
    }
    let own = without_quotes(&lower);
    let words = words(&own);
    let mut heard = Heard::default();
    let (own, pasted) = words.split_at(pasted_from(&words));
    for (words, pasted) in [(own, false), (pasted, true)] {
        for sentence in words.split_inclusive(|word| matches!(*word, "." | "?")) {
            heard.hear(sentence, pasted);
        }
    }
    !heard.change
}

/// What the task has said so far.
#[derive(Default)]
struct Heard {
    /// It asked for something to read.
    told: bool,
    /// It asked for a change.
    change: bool,
    /// The words around it say what happens: "rename a folder and the import
    /// breaks".
    story: bool,
}

/// How clear a request has to be.
enum Proof {
    /// "Fix the login", "add dark mode".
    Named,
    /// "Delete it" or "add a test", but not "add an example".
    AfterTell,
    /// "Fix it."
    Mend,
}

impl Heard {
    fn hear(&mut self, sentence: &[&str], pasted: bool) {
        let clauses = clauses(sentence);
        let Some(first) = clauses.first() else {
            return;
        };
        let question = sentence.ends_with(&["?"]) || first.asks();
        // "Can we drop it, or is it still used?"
        let weighs =
            sentence.contains(&"or") && (question || first.polite && !sentence.contains(&"please"));
        let mut instructs = first.starts_with(STEPS)
            || first.starts_with(TELLS)
            // "Fix, commit and push it"
            || matches!(first.words, [verb] if has(MENDS, verb));
        let (mut requested, mut stated, mut wonders) = (false, false, false);
        for clause in &clauses {
            wonders &= !matches!(clause.link, "but" | "so");
            let proof = if pasted || wonders && !clause.polite {
                Proof::Mend
            } else if self.told {
                Proof::AfterTell
            } else {
                Proof::Named
            };
            let continues = (first.polite || !question) && (instructs || clause.link != "and");
            let tells = clause.starts_with(TELLS) || clause.starts_with(MAKES);
            if !weighs && (clause.polite || continues) && clause.requests(proof) {
                (requested, instructs) = (true, true);
                (self.change, self.story) = (true, stated);
            } else if clause.asks() {
                (requested, self.change) = (false, false);
            } else if tells || clause.starts_with(LOOKS) || clause.wants_to_know() {
                // The steps to a bug, and not "update it and tell me what changed".
                self.change &= !self.story;
                self.told |= tells;
            } else if !clause.starts_with(STEPS) {
                stated = true;
                self.story = self.change;
            }
            wonders |= clause.words.iter().any(|word| has(WONDERS, word));
        }
        if question && !requested {
            (self.change, self.told) = (false, true);
        }
    }
}

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|item| item == word)
}

/// What follows the first of `phrases` that `words` start with.
fn after<'a, 'b>(words: &'a [&'b str], phrases: &'static str) -> Option<&'a [&'b str]> {
    phrases.split(", ").find_map(|phrase| {
        let phrase: Vec<&str> = phrase.split(' ').collect();
        words.strip_prefix(&phrase[..])
    })
}

/// The text without its quotations. "It" stands for a short one, which is a
/// name: rename "Save" to "Store".
fn without_quotes(text: &str) -> String {
    let mut own = String::new();
    let (mut end, mut spaces) = (None, 0);
    for c in text.chars() {
        match (end, c) {
            (Some(quote), _) if c == quote => {
                own.push_str(if spaces < 3 { " it " } else { " , " });
                (end, spaces) = (None, 0);
            }
            (Some(_), _) => spaces += usize::from(c == ' '),
            (None, '"' | '`') => end = Some(c),
            (None, '“') => end = Some('”'),
            (None, '„') => end = Some('“'),
            (None, '«') => end = Some('»'),
            (None, _) => own.push(c),
        }
    }
    own
}

/// Where pasted text begins: at "npm ERR!", after "error:", or with a sentence
/// like "explain this message: …".
fn pasted_from(words: &[&str]) -> usize {
    let mut start = 0;
    for (i, word) in words.iter().enumerate() {
        let sentence = &words[start..i];
        match *word {
            "." | "?" => start = i + 1,
            "err" => return i,
            ":" => {
                if sentence.last().is_some_and(|label| {
                    label.ends_with("error") || has("exception fatal help hint says warning", label)
                }) {
                    return i;
                }
                let about = clauses(sentence).first().is_some_and(|first| {
                    first.asks()
                        || first.starts_with(TELLS)
                        || !first.starts_with("do")
                            && sentence.iter().any(|word| {
                                has("following my plan reproduce steps these this ticket", word)
                            })
                });
                if about {
                    return start;
                }
            }
            _ => {}
        }
    }
    words.len()
}

/// The words of `lower`, with "," or ":" for a pause and "." or "?" for the end
/// of a sentence or line. A dot inside a word ("login.ts") belongs to it.
fn words(lower: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for line in lower.lines() {
        for token in line.split_whitespace() {
            let start = token.trim_start_matches(|c: char| !c.is_alphanumeric());
            let word = start.trim_end_matches(|c: char| !c.is_alphanumeric());
            let tail = &start[word.len()..];
            if !word.is_empty() {
                words.push(word);
            }
            if tail.contains('?') {
                words.push("?");
            } else if tail.contains(['.', '!']) {
                words.push(".");
            } else if tail.contains(':') {
                words.push(":");
            } else if word.is_empty() || tail.contains([',', ';']) {
                words.push(",");
            }
        }
        words.push(".");
    }
    words
}

fn is_pause(word: &str) -> bool {
    matches!(word, "." | "?" | "," | ":")
}

/// A part of a sentence, without its opening.
struct Clause<'a> {
    words: &'a [&'a str],
    /// It opened with "can you" or "please".
    polite: bool,
    /// The word or pause before it.
    link: &'a str,
}

/// The parts of a sentence between pauses, "and", "but" and "so", and before
/// "can you".
fn clauses<'a>(sentence: &'a [&'a str]) -> Vec<Clause<'a>> {
    let mut clauses = Vec::new();
    let (mut start, mut polite, mut link) = (0, false, "");
    for i in 0..=sentence.len() {
        let pause = sentence
            .get(i)
            .is_none_or(|word| is_pause(word) || has("and but so", word));
        let opens = !pause
            && i > start
            && after(&sentence[i..], POLITE).is_some()
            // "How can you …", "if I go ahead"
            && !has(WONDERS, sentence[i - 1])
            && !has("i never not should they to we you", sentence[i - 1]);
        if !(pause || opens) {
            continue;
        }
        let mut words = &sentence[start..i];
        loop {
            if let Some(rest) = after(words, POLITE) {
                polite = true;
                words = rest;
            } else if let Some(rest) = after(words, OPENINGS) {
                words = rest;
            } else {
                break;
            }
        }
        // "Go ahead and" opens what follows it.
        if !words.is_empty() {
            clauses.push(Clause {
                words,
                polite,
                link,
            });
            polite = false;
        }
        link = sentence.get(i).copied().filter(|_| pause).unwrap_or("");
        start = if pause { i + 1 } else { i };
    }
    clauses
}

impl Clause<'_> {
    fn starts_with(&self, list: &str) -> bool {
        self.words.first().is_some_and(|word| has(list, word))
    }

    fn asks(&self) -> bool {
        let orders = matches!(
            self.words,
            ["do", "it" | "not" | "this", ..] | ["do", "the", "following", ..]
        );
        self.starts_with(ASKS) && self.words.len() > 1 && !orders
    }

    /// "Find out why", "no idea what causes it".
    fn wants_to_know(&self) -> bool {
        self.words
            .iter()
            .any(|word| has("how what what's whats why", word))
    }

    /// Whether it starts with a verb for a change and names what to change.
    fn requests(&self, proof: Proof) -> bool {
        let (verb, object) = match self.words {
            ["get", "rid", "of", object @ ..] => ("remove", object),
            ["sort", object @ .., "out"] => ("fix", object),
            ["take", object @ ..] if object.iter().any(|word| has("down off out", word)) => {
                ("remove", object)
            }
            ["i", "need" | "want", object @ ..] | ["get", object @ ..]
                if object.first().is_some_and(|word| has("a an another", word)) =>
            {
                ("create", object)
            }
            [verb, "down" | "just" | "like" | "off" | "on" | "only" | "out" | "up", object @ ..]
                if *verb != "add" && !has(MAKES, verb) =>
            {
                (*verb, object)
            }
            [verb, object @ ..] => (*verb, object),
            [] => return false,
        };
        let Some(next) = object.first() else {
            return self.polite && verb == "fix";
        };
        let put_off = matches!(
            object,
            [.., "later" | "tomorrow"] | [.., "next", "month" | "sprint" | "week"]
        );
        if put_off || happens(object) {
            return false;
        }
        // "Would you mind renaming the button?"
        let verb = if self.polite { verb_of(verb) } else { verb };
        let name = name(object);
        let adds = has(ADDS, verb);
        let makes_part = (adds || has(MAKES, verb)) && has(PARTS, name);
        let it = has("it that them these this those", next);
        match proof {
            Proof::Mend => it && has(MENDS, verb),
            Proof::AfterTell => {
                it && (has(MENDS, verb) || has("delete remove", verb)) || makes_part
            }
            _ if verb == "open" => *next == "a" && has("pr request", name),
            _ if has(TEXTS, name) => false,
            // "Can you make it clear to me?"
            _ if verb == "make" && has(THE, next) => object.get(1) != Some(&"clear"),
            _ if has(MAKES, verb) => {
                let text = has("diagram list overview plan report table", name);
                makes_part || verb == "build" && has("a an another", next) && !text
            }
            _ if !adds && !has(CHANGES, verb) => false,
            // A dot inside a word makes it a file: "update login.ts".
            _ if has(THE, next) || next.contains('.') => true,
            _ if has("a an another some", next) => adds,
            _ => {
                let clear = self.polite
                    || adds
                    || has("install refactor remove rename replace undo", verb)
                    || has("bump change move set switch update upgrade", verb)
                        && object.contains(&"to");
                // "Fix asta voiam să știu" is Romanian.
                let english = object.len() < 4
                    || object
                        .iter()
                        .any(|word| has(THE, word) || has("for of on to with", word));
                clear
                    && english
                    && !has(
                        "anything for from in me no none nothing of on to up us with",
                        next,
                    )
            }
        }
    }
}

/// "Add button is missing", "update the packages has been postponed": the words
/// name something and say what happens to it.
fn happens(object: &[&str]) -> bool {
    object
        .iter()
        .take_while(|word| {
            !has(WONDERS, word) && !has("as because i it they until we while you", word)
        })
        .any(|word| {
            word.ends_with("n't")
                || has(
                    "are did does fails go goes has have is takes was were",
                    word,
                )
        })
}

/// The noun that ends the object's name: "plan" of "me a test plan for the
/// release".
fn name<'a>(object: &[&'a str]) -> &'a str {
    const END: &str = "about as at by called for from if in like named of on that to using when \
        where which who with";
    let mut name = "";
    for word in object {
        if name.is_empty() && has("a an me my some that the this us", word) {
            continue;
        }
        if has(END, word) || word.ends_with("ing") && !name.is_empty() {
            break;
        }
        name = word;
    }
    name
}

/// The verb for a change that `word` is a form of ("renaming", "modified"), or
/// the word itself.
fn verb_of(word: &str) -> &str {
    let form_of = |verb: &&str| {
        word.strip_prefix(verb.trim_end_matches(['e', 'y']))
            .is_some_and(|end| has("ed ied ing ying", end))
    };
    match word {
        "done" => "do",
        "made" => "make",
        "written" => "write",
        _ => [CHANGES, ADDS, MAKES, TOUCHES]
            .iter()
            .find_map(|list| list.split_whitespace().find(form_of))
            .unwrap_or(word),
    }
}

fn is_change(word: &str) -> bool {
    let verb = verb_of(word);
    [CHANGES, ADDS, MAKES, TOUCHES]
        .iter()
        .any(|list| has(list, verb))
}

/// Whether the words forbid a change, put it off or take it back.
fn holds_back(words: &[&str]) -> bool {
    (0..words.len()).any(|i| after(&words[i..], HOLDS).is_some())
        || words
            .split(|word| is_pause(word) || *word == "but")
            .any(|part| (0..part.len()).any(|i| holds_back_at(part, i)))
}

fn holds_back_at(part: &[&str], i: usize) -> bool {
    let (before, rest) = (&part[..i], &part[i + 1..]);
    let last = before.last().copied().unwrap_or("");
    let next = rest.first().copied().unwrap_or("");
    let any = |words: &[&str], list: &str| words.iter().any(|word| has(list, word));
    match part[i] {
        "keep" | "leave" => {
            is_project(rest)
                && (rest.last().is_some_and(|word| has(PROJECT, word))
                    || any(
                        rest,
                        "alone as be exactly for intact unchanged until untouched way",
                    ))
        }
        "hands" if next == "off" => is_project(&rest[1..]),
        "forget" if before.is_empty() => matches!(rest, ["it" | "that"]),
        "remain" | "remains" | "stay" | "stays" => {
            has("as the unchanged untouched", next) && any(before, PROJECT)
        }
        "just" | "only" if has(TELLS, next) => !has("don't dont not", last),
        "only" | "read-only" if part[i] == "read-only" || last == "read" => {
            next.is_empty() || has("for please", next)
        }
        // "In your answer", "in the chat window".
        "answer" | "chat" | "reply" | "response" => {
            (next.is_empty() || has("please window", next))
                && before.iter().rev().take(2).any(|w| *w == "in")
        }
        "i'll" | "will" if part[i] == "i'll" || last == "i" => next == "paste" || is_change(next),
        "allowed" | "permitted" if last == "not" => {
            any(before, "changes edits") || before.iter().any(|word| is_change(word))
        }
        // "Change absolutely nothing", "delete none of them".
        "none" | "nothing" if before.iter().rev().take(2).any(|word| is_change(word)) => {
            next != "else"
        }
        "not" if has("in into", next) => is_project(&rest[1..]),
        // "Show me the diff first", but "show the newest entries first"
        "first" if next.is_empty() => {
            let start = before.iter().rposition(|w| has("and then", w));
            match &before[start.map_or(0, |at| at + 1)..] {
                ["let", "me", ..] => true,
                [tell, "me", ..] => *tell == "send" || has(TELLS, tell),
                [tell, ..] => has("describe explain outline propose sketch suggest", tell),
                [] => false,
            }
        }
        _ => is_no(part, i) && forbids(before, rest),
    }
}

/// Whether the word at `i` negates what follows. "The title does not change"
/// and "there is no way to edit it" tell what happens.
fn is_no(part: &[&str], i: usize) -> bool {
    const IS: &str = "are did does has have is was were";
    let last = if i > 0 { part[i - 1] } else { "" };
    let next = part.get(i + 1).copied().unwrap_or("");
    match part[i] {
        // "Nothing happens", but "nothing gets written"
        "nothing" if next.ends_with('s') => has("goes gets", next),
        "no" | "none" | "not" | "nothing" => {
            !has(IS, last) || has("allowed necessary need permitted to", next)
        }
        "avoid" | "don't" | "dont" | "forbid" | "never" | "nobody" | "refrain" | "resist"
        | "stop" | "without" => true,
        word => word.ends_with("n't") && last == "you",
    }
}

/// Whether the words after a "don't" keep the agent from any change, and not
/// only from changing the tests.
fn forbids(before: &[&str], rest: &[&str]) -> bool {
    // "Remove it. Actually, please don't.", "... please do not."
    if rest.is_empty() {
        return before
            .iter()
            .all(|word| has("actually do no please so", word));
    }
    rest.iter().enumerate().any(|(i, word)| {
        let object = &rest[i + 1..];
        if has("changes edits modifications", word) {
            // "No changes", "don't make any changes", but not "don't commit the
            // changes" or "no changes to the tests".
            let verb = rest[..i]
                .iter()
                .rfind(|word| !has("any code file further more the", word));
            return verb.is_none_or(|verb| has("apply do make making need want", verb))
                && !matches!(object, ["in" | "to", object @ ..] if !is_project(object));
        }
        // "Update the docs without changing any code"
        let only_text = object.contains(&"code")
            && before
                .iter()
                .any(|word| has("docs documentation readme", word));
        is_change(word)
            && !has("commit merge push", verb_of(word))
            && !only_text
            && is_project(object)
    })
}

/// Whether the object of a change is the whole project: "anything", "the
/// files", "it", or nothing at all.
fn is_project(object: &[&str]) -> bool {
    let Some(start) = object.iter().position(|word| {
        !has(
            "a absolutely actual actually all any at even existing in my of one original our \
             please single source that the these this those to your",
            word,
        )
    }) else {
        return true;
    };
    let limited = match object[start + 1..] {
        ["besides" | "else" | "except" | "other" | "outside", ..] => true,
        // "Don't change the file names"
        [name, ..] if name.ends_with('s') && !has(PROJECT, name) => {
            !has("always as contents is this unless", name)
        }
        // "Without changing anything in the API"
        ["in", "the", name, ..] => !has(PROJECT, name) && name != "folder",
        _ => false,
    };
    !limited
        && (has(PROJECT, object[start])
            || has("and for here now or there today until yet", object[start]))
}

#[cfg(test)]
mod tests {
    use super::only_asks;

    #[track_caller]
    fn assert_all(asks: bool, tasks: &[&str]) {
        let wrong: Vec<_> = tasks
            .iter()
            .filter(|task| only_asks(task) != asks)
            .collect();
        assert!(wrong.is_empty(), "expected {asks}: {wrong:#?}");
    }

    #[test]
    fn a_task_that_rules_changes_out_starts_read_only() {
        assert_all(
            true,
            &[
                "Don't change anything, just tell me how the login works.",
                "Don’t change anything, just tell me how the login works.",
                "Please don't edit any files, only explain the build script.",
                "Without changing any code, tell me why the tests are slow.",
                "Look at the login code and tell me what is wrong, do not fix it.",
                "Find out why the build fails, but leave the files alone.",
                "I only want to understand how the payments work, nothing should be modified.",
                "Check whether the migration is safe, don't run or change it.",
                "I don't want you to change the code, I want to know how it works.",
                "Suggest improvements but don't apply them.",
                "Report every unused function, delete none of them.",
                "Fix nothing, I just want your opinion on the parser.",
                "Before you change anything, tell me your plan.",
                "Refactor? No. Just tell me if it is worth it.",
                "Write down what you would change but leave the code as it is.",
                "Look at the parser, don't change anything, and write me a summary.",
                "Don't touch the code, just write up what you find.",
                "I don't want you to change anything, just write up what you find.",
                "Read only please. Make a table of the settings and where each one is used.",
                "You must not change anything. Write a short description of the login flow.",
                "Write a design for the new login, but do not implement it yet.",
                "Hands off the code, I only want your opinion.",
                // The change is named, and held back.
                "Fix the login bug, but don't change any files yet.",
                "Update the parser. Make no changes yet, show me the plan first.",
                "Fix the label without changing anything.",
                "Rename the helper, but leave the files alone for now.",
                "Clean up the parser, but wait for my answer first.",
                "Update the config and show me the diff before you save it.",
                "Refactor the parser. This is a dry run, nothing gets written to disk.",
                "Write the migration in your answer, I'll add it myself.",
                "Write a test for the parser in the chat.",
                "Write the test here, not in the project.",
                "Not a single line of code is to be changed, write the test as text.",
                "There is no need to change the code. Write a test for the parser as text.",
                "Editing is not allowed. Write a test for the parser.",
                "You are not allowed to change any files. Write a test for the parser as text.",
                "As a thought experiment, remove the cache and tell me what breaks.",
                "Rename the helper tomorrow.",
                "Remove the old parser. Actually, please don't.",
                "Remove the old parser. Actually, please do not.",
                "What is wrong with the login test? Do not, under any circumstances, fix it.",
                "Fix the login bug but show me the diff first.",
                "Update the config, but explain your approach first.",
                "Rename the helper but let me review it first.",
                "Change the headline, but only after I've asked my partner, so not right now.",
                "Rename the button. No, forget it.",
                "Delete the old folder. Scratch that, just list what is in it.",
            ],
        );
    }

    #[test]
    fn a_task_that_limits_its_change_can_edit() {
        assert_all(
            false,
            &[
                "Add a dark mode, but don't touch the settings page.",
                "Rename the button. Don't change anything else.",
                "Fix the login bug without changing anything in the API",
                "Update the docs without changing any code",
                "Upgrade the parser, but don't make changes to the tests",
                "Update the API without breaking changes.",
                "Refactor the parser and don't break anything.",
                "Fix the login bug, but don't push it yet.",
                "Fix the bug and don't commit the changes.",
                "Don't delete the tests, fix them.",
                "The settings don't save any changes, fix it.",
                "Update the README, nothing else.",
                "Do not touch the tests, fix the parser.",
                "Fix the layout without changing the colors.",
                "Don't just tell me what is wrong, fix it.",
                "Fix the broken link in the footer, but don't touch anything else.",
                "Create the pull request but don't merge it.",
                "Rename the helper but don't change the file names.",
                "Check the spelling and correct it, but hands off the product names.",
                "Add a cache, and don't forget it has to expire.",
                "Hide the menu until the page has loaded.",
                "Nothing happens when I press save. Please repair it.",
                "Fix the history list, but show the newest entries first.",
                "Remove the old parser, and clean up its tests first.",
            ],
        );
    }

    #[test]
    fn a_task_that_wants_an_answer_starts_read_only() {
        assert_all(
            true,
            &[
                "Explain how the hotkey tap works",
                "Can you explain how login works?",
                "Is the retry limit used anywhere",
                "Is the pill timer tested?",
                "Show me where the retry limit is set.",
                "Take a look at the failing tests and only report back.",
                "Read-only: list the open questions in the code.",
                "Investigate the crash on launch",
                "Run the tests and tell me what fails.",
                "Could you walk me through the login flow?",
                "What did the last commit change?",
                "I want to know whether we still use the old client.",
                // Something to read is not a change to the project.
                "Write me a summary of the login code.",
                "Make a plan for the new login, do not start with it yet.",
                "Create an overview of the modules, in chat only.",
                "Update me on the state of the migration.",
                "Check the config and make sure it is valid.",
                "Build the project and tell me whether it passes.",
            ],
        );
    }

    #[test]
    fn a_verb_inside_a_question_is_not_a_request() {
        assert_all(
            true,
            &[
                "Does the form validate and update the user?",
                "Does the form validate and update the user",
                "Should we add a theme?",
                "Is it safe to delete the old folder?",
                "How would you refactor the parser?",
                "Tell me how to clean and rebuild the cache.",
                "Explain how the workers fetch and update the jobs.",
                "Find where we create and delete sessions.",
                "Check the create, update and delete buttons.",
            ],
        );
    }

    #[test]
    fn something_to_read_is_not_a_change() {
        assert_all(
            true,
            &[
                "Explain the login flow and make it short.",
                "Explain the parser. Add an example.",
                "Compare the two caches and put the result in a table.",
                "Make a plan first, then wait for my answer.",
                "Make me a table with all the endpoints.",
                "Write a commit message for my changes.",
                "Write a test plan for the release.",
                "Create a class diagram of the parser.",
                "Generate a list of all unused files.",
                "I need a table with all the endpoints.",
                "Write me a summary of the login code and add an example.",
                "How does the login work? Add a diagram.",
                "Correct the grammar in my last sentence.",
                "Convert 5 miles to km.",
            ],
        );
    }

    #[test]
    fn a_description_is_not_a_request() {
        assert_all(
            true,
            &[
                "Add, edit and delete all work, but search does not.",
                "Push notifications don't arrive on Android, find out why.",
                "Delete requests return 405. Explain why.",
                "Update button does nothing.",
                "Add button is missing on small screens, tell me why.",
                "Deleting a project does not remove its files",
                "Rename a folder and the import breaks. What causes that?",
                "Change the language and nothing happens, any idea why",
                "The workers fetch and update the jobs.",
                "Show me the functions that add and remove the listeners.",
                "Tell me what happens when I create a user and then delete it.",
                "Update emails go to spam.",
                "Rename the folder and the import breaks. Look into it.",
                "Open the settings. Change the language. The app freezes. Find out why.",
                "Steps to reproduce: open the settings, change the language. The app freezes.",
            ],
        );
    }

    #[test]
    fn an_opinion_is_not_a_request() {
        assert_all(
            true,
            &[
                "Would you merge this?",
                "Would you refactor the parser or leave it as it is?",
                "Can we delete the old migrations, or are they still used somewhere?",
                "Can you delete the old folder, or does something need it?",
                "Tell me how you would clean up the parser.",
                "Delete the old folder. Is that safe?",
            ],
        );
    }

    #[test]
    fn quoted_and_pasted_text_is_not_a_request() {
        assert_all(
            true,
            &[
                "The comment says \"Remove this after the release\". Do we still need it?",
                "The readme says “delete the cache first”",
                "Explain this message: Migrations are pending. Update the schema first.",
                "Why do I get this?\nerror: failed to push some refs\nhint: Merge the remote changes first.",
                "npm ERR! Fix the upstream dependency conflict, or retry\nnpm ERR! this command with --force\nWhat does this mean?",
                "Build fails with error: Update the lockfile first.",
                "Review my plan: rename the folder, update the imports, delete the old files.",
                "Rewrite this so it sounds friendlier: \"Fix your password or you will be locked out.\"",
            ],
        );
        assert_all(
            false,
            &[
                "Rename the button to \"Save\".",
                "Do the following: rename the folder and update the imports.",
                "TypeError: total is undefined at cart.js:42\nPlease fix it.",
            ],
        );
    }

    #[test]
    fn a_task_that_asks_for_a_change_can_edit() {
        assert_all(
            false,
            &[
                "Fix the failing login test",
                "Fix login bug.",
                "Add dark mode.",
                "improve the print layout",
                "Can you fix the failing login test?",
                "Could you please add dark mode to the settings page?",
                "Would you mind renaming the button?",
                "Can we drop the old parser?",
                "Can you help me fix the login test?",
                "Let's replace the old icons.",
                "Hi, can you update login.ts?",
                "I'd like you to move the logo to the left.",
                "Go ahead and delete the old folder.",
                "Write me a test for the date parser.",
                "Create a summary card for the dashboard.",
                "Build a settings page with two tabs.",
                "Fix the crash that happens when there is no network.",
                "Commit the fix and open a pull request.",
                "Fix, commit and push it",
                "Open a pull request for the fix",
                "Add the missing tests.",
                "Change button color to green.",
                "Update login.ts so that it is easier to test.",
                "Get rid of the old icons.",
                "Turn off the animation on slow devices.",
                "Users can't log out, sort it out please.",
                "Take the banner down, the promotion is over.",
                "Create a page called Team and put a button in the menu.",
                "You can delete the old folder.",
                "I need a new button on the settings page.",
                // Spoken, without a pause before the request.
                "hey the footer links are all broken can you repair them",
                "okay that makes sense now go ahead and apply the fix",
            ],
        );
    }

    #[test]
    fn a_change_with_a_report_can_edit() {
        assert_all(
            false,
            &[
                "Fix the login bug. Then tell me why it happened.",
                "Update the dependencies and tell me what changed and why.",
                "Rename the button. Give me a short summary when you are done.",
                "Check the config, fix the paths and tell me what was wrong.",
            ],
        );
    }

    #[test]
    fn a_change_named_after_a_look_can_edit() {
        assert_all(
            false,
            &[
                "Find the bug in the login form and fix it",
                "Review the login code and fix what is wrong.",
                "Find out why the build fails and fix it.",
                "Check the tests, fix what fails",
                "Look into the crash and clean up the leftovers.",
                "Explain the old parser and then delete it.",
                "What is wrong with the login? Fix it.",
                "How does the cache work, and can you make it faster?",
                "The login test fails, so can you fix it?",
                "Is the timer tested? Add a test if not.",
                "Is the old client still used? If not, delete it.",
                "The login button does nothing, make it work.",
            ],
        );
    }

    #[test]
    fn a_task_without_clear_words_starts_read_only() {
        assert_all(
            true,
            &[
                "",
                "Dark mode for the settings page.",
                "The button should be blue.",
                "Nu modifica nimic, doar spune-mi cum funcționează autentificarea.",
                "Repară testele care pică.",
                "Ändere nichts, sag mir nur, was der Build macht.",
                "Corrige les tests qui échouent.",
                // Words that English shares with them.
                "Change rien, dis-moi juste comment marche la connexion.",
                "Port 3000 ist belegt. Finde heraus, wer ihn benutzt.",
                "Merge greu aplicația, uită-te și spune-mi de ce.",
                "Merge a picat pe main, spune-mi de ce.",
                "Fix asta voiam să știu, unde se salvează setările.",
            ],
        );
    }
}
