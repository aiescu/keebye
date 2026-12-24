//! Short pieces of a longer text, for a line on the page.

use std::path::Path;

/// `text` on one line, cut to at most `max` characters.
pub fn shorten(text: &str, max: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        one_line.chars().take(max - 1).collect::<String>() + "…"
    }
}

/// `text` cut to at most `max` bytes on a character boundary, with "…" when
/// it was cut. Line breaks are kept.
pub fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// The first line with something on it, for a title.
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// A path as shown: relative to `dir` when inside it.
pub fn shown_path(path: &str, dir: &Path) -> String {
    Path::new(path)
        .strip_prefix(dir)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_never_splits_a_character() {
        assert_eq!(clip("ééé", 5), "é…");
        assert_eq!(clip("abc", 5), "abc");
        assert_eq!(shorten(" one\n two ăș ", 20), "one two ăș");
        assert_eq!(shorten("ășășăș", 4), "ășă…");
    }

    #[test]
    fn a_path_inside_the_folder_is_short() {
        let dir = Path::new("/code/site");
        assert_eq!(shown_path("/code/site/src/a.css", dir), "src/a.css");
        assert_eq!(shown_path("/code/other/a.css", dir), "/code/other/a.css");
        assert_eq!(shown_path("/code/site", dir), "/code/site");
        assert_eq!(first_line("\n  \n Hello \nthere"), "Hello");
    }
}
