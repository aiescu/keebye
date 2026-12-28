//! An invitation in the words of the user, handed to their own mail or
//! messages app. Keebye sends nothing and counts nothing: these are links with
//! a text in them, and the other app shows the text before anything is sent.

const SUBJECT: &str = "I write by voice now";

/// Where an invitation opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Mail,
    Messages,
}

impl Channel {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "mail" => Some(Self::Mail),
            "messages" => Some(Self::Messages),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteError {
    Empty,
    TooLong,
}

/// The link that opens `text` in `channel`, at most `limit` bytes long.
pub fn link(channel: Channel, text: &str, limit: usize) -> Result<String, InviteError> {
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    let words: String = lines
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    if words.trim().is_empty() {
        return Err(InviteError::Empty);
    }
    let made = match channel {
        // Mail wants both signs at the end of a line.
        Channel::Mail => format!(
            "mailto:?subject={}&body={}",
            encoded(SUBJECT),
            encoded(&words.replace('\n', "\r\n"))
        ),
        Channel::Messages => format!("sms:?&body={}", encoded(&words)),
    };
    if made.len() > limit {
        return Err(InviteError::TooLong);
    }
    Ok(made)
}

/// Everything but letters, digits and four safe signs is written as its bytes,
/// so no text can end the field it stands in.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte))
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_gets_a_subject_and_the_whole_text() {
        assert_eq!(
            link(Channel::Mail, "Try it.\n\nhttps://keebye.com", 2_000).unwrap(),
            "mailto:?subject=I%20write%20by%20voice%20now&body=Try%20it.%0D%0A%0D%0Ahttps%3A%2F%2Fkeebye.com"
        );
    }

    #[test]
    fn messages_gets_the_text_alone() {
        assert_eq!(
            link(Channel::Messages, "Try it.\nNow", 2_000).unwrap(),
            "sms:?&body=Try%20it.%0ANow"
        );
    }

    #[test]
    fn nothing_in_the_text_can_add_a_field_or_a_recipient() {
        for channel in [Channel::Mail, Channel::Messages] {
            let made = link(channel, "a&bcc=x@y.z?to=1#c%0A+\"é\u{0}", 2_000).unwrap();
            let body = made.split_once("body=").unwrap().1;
            assert!(
                body.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~%".contains(&b)),
                "{body}"
            );
            assert!(body.contains("%26bcc%3Dx%40y.z%3Fto%3D1%23c%250A%2B%22%C3%A9"));
            // A control character is no text.
            assert!(!body.contains("%00"));
        }
    }

    #[test]
    fn line_ends_of_every_system_become_one_line_end() {
        let made = |text| link(Channel::Mail, text, 2_000).unwrap();
        assert_eq!(made("a\r\nb"), made("a\nb"));
        assert_eq!(made("a\rb"), made("a\nb"));
    }

    #[test]
    fn an_empty_or_an_endless_text_opens_nothing() {
        for text in ["", " \n\t ", "\u{0}"] {
            assert_eq!(link(Channel::Mail, text, 2_000), Err(InviteError::Empty));
        }
        let fits = link(Channel::Messages, "abc", 2_000).unwrap();
        assert!(link(Channel::Messages, "abc", fits.len()).is_ok());
        assert_eq!(
            link(Channel::Messages, "abc", fits.len() - 1),
            Err(InviteError::TooLong)
        );
    }

    #[test]
    fn only_the_two_known_apps_have_a_name() {
        assert_eq!(Channel::parse("mail"), Some(Channel::Mail));
        assert_eq!(Channel::parse("messages"), Some(Channel::Messages));
        for name in ["", "Mail", "sms", "https://example.com"] {
            assert_eq!(Channel::parse(name), None);
        }
    }
}
