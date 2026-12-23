//! "Work until": how long a run may go on by itself, and the check that
//! Keebye runs after each finished round.
//!
//! That an agent has finished and that its work was checked are two facts.
//! Only a check that passed makes the second one.

const MOST_COMMAND_CHARS: usize = 300;

/// A program and its arguments. No shell reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

const ONE_COMMAND: &str = "Write one plain command, like npm test. Signs such as |, &&, ; > or $ do not work here. For several steps, name a script of your project.";
const OPEN_QUOTE: &str = "A quotation mark in the check is not closed.";
const TOO_LONG: &str = "This check is too long. Put it into a script of your project.";
const SETTING_FIRST: &str =
    "The check has to begin with a program. Put settings like CI=1 into a script of your project.";

/// Splits what the person wrote into words. Keebye runs it without a shell, so
/// what only a shell understands is refused instead of taken literally.
pub fn command(text: &str) -> Result<Command, String> {
    if text.chars().count() > MOST_COMMAND_CHARS {
        return Err(TOO_LONG.into());
    }
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.trim().chars() {
        match quote {
            Some(open) if c == open => quote = None,
            _ if c.is_control() => return Err(ONE_COMMAND.into()),
            Some('"') if matches!(c, '$' | '`') => return Err(ONE_COMMAND.into()),
            Some(_) => word.get_or_insert_default().push(c),
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None if "|&;<>()$`*?".contains(c) => return Err(ONE_COMMAND.into()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(OPEN_QUOTE.into());
    }
    words.extend(word);
    let mut words = words.into_iter();
    let program = words.next().filter(|program| !program.is_empty());
    let program = program.ok_or(ONE_COMMAND)?;
    if program.contains('=') {
        return Err(SETTING_FIRST.into());
    }
    Ok(Command {
        program,
        args: words.collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let command = command(text).unwrap();
        std::iter::once(command.program)
            .chain(command.args)
            .collect()
    }

    #[test]
    fn a_check_is_split_into_words_without_a_shell() {
        assert_eq!(words("npm test"), ["npm", "test"]);
        assert_eq!(
            words("  cargo  test -p 'my core' --  \"two words\" "),
            ["cargo", "test", "-p", "my core", "--", "two words"]
        );
        // Windows paths keep their backslashes, and an empty word stays one.
        assert_eq!(
            words(r#".\check.cmd "C:\My Tools" '' a"b c"d"#),
            [r".\check.cmd", r"C:\My Tools", "", "ab cd"]
        );
        // In quotes these are plain signs for a shell too.
        assert_eq!(words("rg 'a|b$' src"), ["rg", "a|b$", "src"]);
    }

    #[test]
    fn what_only_a_shell_understands_is_refused() {
        for text in [
            "npm test && rm -rf x",
            "npm test; ls",
            "a | b",
            "a > b",
            "a < b",
            "echo $HOME",
            "echo \"$HOME\"",
            "echo `ls`",
            "echo \"`ls`\"",
            "echo $(ls)",
            "(a)",
            "ls *.ts",
            "a &",
            "npm test\nls",
            "npm 'te\nst'",
            "",
            "   ",
            "'' a",
        ] {
            assert_eq!(command(text), Err(ONE_COMMAND.into()), "{text}");
        }
        assert_eq!(command("a 'b"), Err(OPEN_QUOTE.into()));
        assert_eq!(command("CI=1 npm test"), Err(SETTING_FIRST.into()));
        assert_eq!(command(&"a".repeat(301)), Err(TOO_LONG.into()));
    }
}
