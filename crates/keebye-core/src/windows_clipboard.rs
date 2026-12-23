//! What to save of the Windows clipboard before a paste replaces it, and how
//! Keebye's own text has to look on it.
//!
//! Windows lists a copied item in several formats, and most of them are plain
//! memory that can be copied and put back. The native side
//! (`src-tauri/src/pasteboard/windows.rs`) lists the formats and moves the
//! bytes. The choice is made here, where it can be tested on any computer.

use std::time::Duration;

// The formats that Windows itself defines, from winuser.h.
const TEXT: u32 = 1;
const BITMAP: u32 = 2;
const METAFILE: u32 = 3;
const OEM_TEXT: u32 = 7;
const DIB: u32 = 8;
const PALETTE: u32 = 9;
const UNICODE_TEXT: u32 = 13;
const ENHANCED_METAFILE: u32 = 14;
const FILE_LIST: u32 = 15;
const DIB_V5: u32 = 17;

/// Names that only mean something while the app that copied them still owns the
/// clipboard. Office can also show a message or change the document when a
/// program asks for one of its links.
const LIVE: [&str; 11] = [
    "AsyncFlag",
    "DataObject",
    "Embed Source",
    FILE_CONTENTS,
    "FileGroupDescriptorW",
    "Link Source",
    "Link Source Descriptor",
    "Native",
    "ObjectLink",
    "Ole Private Data",
    "OwnerLink",
];

/// Files that exist only inside the app that copied them, such as a mail
/// attachment. Windows hands out one of them at a time, on request. Explorer can
/// offer ordinary files like this too, beside the plain list of their paths.
const FILE_CONTENTS: &str = "FileContents";

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_millis(300);

/// The formats to copy so that the clipboard can be put back, given every
/// format on it with its registered name. `None` when that cannot be done.
pub fn formats_to_save(formats: &[(u32, String)]) -> Option<Vec<u32>> {
    let has = |any: &[u32]| formats.iter().any(|(format, _)| any.contains(format));
    let named = |name: &str, names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    if !has(&[FILE_LIST])
        && formats
            .iter()
            .any(|(_, name)| named(name, &[FILE_CONTENTS]))
    {
        return None;
    }
    // Excel and Word offer a drawing of the copied text. A long table takes
    // seconds to draw, and the text formats hold the same content.
    let drawing = has(&[TEXT, UNICODE_TEXT]) && has(&[METAFILE, ENHANCED_METAFILE]);
    let mut picture = drawing;
    let save: Vec<u32> = formats
        .iter()
        .filter(|(format, name)| match *format {
            // Handles to drawing objects. Windows always lists a bitmap as
            // plain memory too.
            BITMAP | PALETTE | METAFILE | ENHANCED_METAFILE => false,
            // Formats that an app keeps for itself.
            0x80..=0x8F | 0x200..=0x3FF => false,
            // Windows makes these again from the text or picture it lists first.
            TEXT | OEM_TEXT => !has(&[UNICODE_TEXT]),
            DIB | DIB_V5 => !std::mem::replace(&mut picture, true),
            _ => !named(name, &LIVE),
        })
        .map(|(format, _)| *format)
        .collect();
    (formats.is_empty() || !save.is_empty()).then_some(save)
}

/// Whether a backup may go on. Someone is waiting for the dictated words, and
/// an app can take its time to deliver what it promised.
pub fn worth_saving(bytes: usize, elapsed: Duration) -> bool {
    bytes <= MAX_BYTES && elapsed <= MAX_TIME
}

/// `text` with the line breaks of Windows. Classic text fields show nothing
/// for a line feed alone, so two lines would run together.
pub fn windows_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(formats: &[(u32, &str)]) -> Option<Vec<u32>> {
        let formats: Vec<_> = formats.iter().map(|(f, n)| (*f, n.to_string())).collect();
        formats_to_save(&formats)
    }

    #[test]
    fn text_pictures_and_files_are_saved_once_in_their_order() {
        let none = "";
        // Nothing copied, and plain text with what Windows adds to it.
        assert_eq!(save(&[]), Some(vec![]));
        assert_eq!(
            save(&[(13, none), (16, none), (1, none), (7, none)]),
            Some(vec![13, 16])
        );
        // An old app copies ANSI text only.
        assert_eq!(
            save(&[(1, none), (16, none), (7, none)]),
            Some(vec![1, 16, 7])
        );
        // From a browser.
        assert_eq!(
            save(&[(0xC0A1, "HTML Format"), (13, none), (16, none), (1, none)]),
            Some(vec![0xC0A1, 13, 16])
        );
        // The Print Screen key, then a screenshot tool with its own format.
        assert_eq!(save(&[(2, none), (8, none), (17, none)]), Some(vec![8]));
        assert_eq!(
            save(&[(0xC0A2, "PNG"), (17, none), (2, none), (8, none), (9, none)]),
            Some(vec![0xC0A2, 17])
        );
        // A picture from a web page, with its address as text.
        assert_eq!(save(&[(13, none), (8, none), (2, none)]), Some(vec![13, 8]));
        // Files from Explorer.
        assert_eq!(
            save(&[
                (0xC009, "DataObject"),
                (0xC0B0, "Shell IDList Array"),
                (0xC0B1, "Preferred DropEffect"),
                (0xC0B2, "AsyncFlag"),
                (15, none),
                (0xC0B3, "FileNameW"),
                (0xC0B4, "FileContents"),
                (0xC0B5, "FileGroupDescriptorW"),
                (0xC013, "Ole Private Data"),
            ]),
            Some(vec![0xC0B0, 0xC0B1, 15, 0xC0B3])
        );
    }

    #[test]
    fn a_table_is_saved_without_its_drawing_or_its_links() {
        assert_eq!(
            save(&[
                (0xC009, "DataObject"),
                (14, ""),
                (3, ""),
                (2, ""),
                (0xC0C0, "XML Spreadsheet"),
                (0xC0C1, "HTML Format"),
                (13, ""),
                (1, ""),
                (0xC0C2, "Rich Text Format"),
                (0xC00B, "embed source"),
                (0xC00D, "Link Source"),
                (0xC00F, "Link Source Descriptor"),
                (0xC0C3, "Object Descriptor"),
                (8, ""),
                (17, ""),
            ]),
            Some(vec![0xC0C0, 0xC0C1, 13, 0xC0C2, 0xC0C3])
        );
    }

    #[test]
    fn a_clipboard_that_cannot_be_put_back_is_left_alone() {
        // Attachments from a mail app.
        assert_eq!(
            save(&[(0xC0D0, "FileGroupDescriptorW"), (0xC0D1, "FileContents")]),
            None
        );
        // Nothing but a drawing, or formats that an app keeps for itself.
        assert_eq!(save(&[(14, ""), (3, "")]), None);
        for private in [0x80, 0x81, 0x82, 0x83, 0x8E, 0x200, 0x2FF, 0x300, 0x3FF] {
            assert_eq!(save(&[(private, "")]), None, "{private:#x}");
            assert_eq!(save(&[(private, ""), (13, "")]), Some(vec![13]));
        }
    }

    #[test]
    fn line_breaks_become_windows_ones_and_are_never_doubled() {
        assert_eq!(windows_line_breaks("a\nb\r\nc"), "a\r\nb\r\nc");
        assert_eq!(windows_line_breaks("\n\na\n"), "\r\n\r\na\r\n");
        let own = windows_line_breaks("Bună,\nAna");
        assert_eq!(windows_line_breaks(&own), own);
        assert_eq!(windows_line_breaks("one line"), "one line");
    }

    #[test]
    fn a_backup_stops_at_its_size_and_time_limits() {
        let quick = Duration::from_millis(20);
        // Two screens in 4K, 32 bits per pixel.
        assert!(worth_saving(2 * 3840 * 2160 * 4, quick));
        assert!(worth_saving(MAX_BYTES, MAX_TIME));
        assert!(!worth_saving(MAX_BYTES + 1, quick));
        assert!(!worth_saving(10, Duration::from_millis(301)));
    }
}
