//! Real AppKit pasteboard operations. Each test thread gets its own unique
//! name, never a fallback to the user's clipboard. No app activation or input.
use super::*;
use objc2::rc::autoreleasepool;

// Also serialize the fixture's direct AppKit setup, simulated external
// writes and cleanup. Production operations already hold PB_LOCK.
static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

struct PrivateBoard(Retained<NSPasteboard>);

impl Drop for PrivateBoard {
    fn drop(&mut self) {
        let _serial = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: -releaseGlobally is a no-argument, void NSPasteboard
        // method. Only this fixture owns this unique name. The generated
        // bindings omit the method due to its oneway annotation.
        unsafe {
            let _: () = objc2::msg_send![&*self.0, releaseGlobally];
        }
    }
}

thread_local! {
    static BOARD: PrivateBoard = PrivateBoard(NSPasteboard::pasteboardWithUniqueName());
}

pub(super) fn clipboard() -> Retained<NSPasteboard> {
    BOARD.with(|board| board.0.clone())
}

fn with_board(test: impl FnOnce(&NSPasteboard) + std::panic::UnwindSafe) {
    let _serial = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    autoreleasepool(|_| {
        let board = clipboard();
        board.clearContents();
        test(&board);
        board.clearContents();
    });
}

type Item<'a> = &'a [(&'a str, &'a [u8])];

fn put(board: &NSPasteboard, items: &[Item<'_>]) {
    let objects: Vec<_> = items
        .iter()
        .map(|formats| {
            let item = NSPasteboardItem::new();
            for (ty, bytes) in *formats {
                assert!(item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(ty)));
            }
            item
        })
        .collect();
    let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = objects
        .iter()
        .map(|item| ProtocolObject::from_ref(&**item))
        .collect();
    board.clearContents();
    assert!(board.writeObjects(&NSArray::from_slice(&writers)));
}

fn replace_bytes(board: &NSPasteboard, ty: &str, bytes: &[u8]) {
    let before = board.changeCount();
    assert!(board.setData_forType(Some(&NSData::with_bytes(bytes)), &NSString::from_str(ty)));
    // setData:forType: can update existing bytes without a new declaration.
    assert_eq!(board.changeCount(), before);
}

const TEXT: &str = "Ședința de mâine — 東京 🔊";

#[test]
fn empty_board_round_trip_is_tagged_and_one_time() {
    with_board(|board| {
        let before = draft_snapshot().unwrap();
        assert!(before.items.is_empty());
        let session = write_draft(TEXT, &before).unwrap();
        assert!(Uuid::parse_str(&session.uuid).is_ok());
        assert_eq!(session.change_count, board.changeCount());
        assert!(owns_write(&session));
        assert_eq!(read_plain_text().as_deref(), Some(TEXT));
        for (ty, bytes) in [
            (UTTI_SESSION, session.uuid.as_bytes()),
            (UTTI_TRANSIENT, b"1"),
            (UTTI_CONCEALED, b"1"),
        ] {
            assert_eq!(
                board.dataForType(&NSString::from_str(ty)).unwrap().to_vec(),
                bytes
            );
        }
        assert!(restore_if_owned(&before, &session));
        assert!(snapshot().items.is_empty());
        assert!(!owns_write(&session));
        assert!(!restore_if_owned(&before, &session));
    });
}

#[test]
fn multiple_items_and_rich_representations_round_trip_byte_for_byte() {
    with_board(|board| {
        put(
            board,
            &[
                &[
                    ("public.rtf", br"{\rtf1 hello}"),
                    // Declare the fallbacks after the RTF so AppKit needn't
                    // synthesize a promised representation from the RTF.
                    (
                        "public.utf16-external-plain-text",
                        b"\xff\xfeh\0e\0l\0l\0o\0",
                    ),
                    (UTTI_PLAIN_TEXT, b"hello"),
                    ("public.html", b"<b>hello</b>"),
                ],
                &[("public.png", b"\x89PNG\r\n\x1a\n\x00\xff")],
            ],
        );
        let original = draft_snapshot().unwrap();
        assert_eq!(original.items.len(), 2);
        let session = write_draft(TEXT, &original).unwrap();
        assert!(restore_if_owned(&original, &session));
        assert_eq!(snapshot().items, original.items);
        let best_effort = snapshot();
        let fallback = write_tagged("Another task").unwrap();
        assert!(restore_if_owned(&best_effort, &fallback));
        assert_eq!(snapshot().items, original.items);
    });
}

#[test]
fn generic_text_aliases_round_trip_only_with_plain_text_on_the_same_item() {
    with_board(|board| {
        let text = (UTTI_PLAIN_TEXT, b"example".as_slice());
        for alias in ["public.text", "public.plain-text"] {
            let extra = (alias, b"example".as_slice());
            put(board, &[&[extra], &[text]]);
            assert!(draft_snapshot().is_none());
            put(board, &[&[extra, text, (UTTI_CONCEALED, b"")]]);
            assert!(draft_snapshot().is_none());
            put(board, &[&[extra, text]]);
            let original = draft_snapshot().expect("a plain selection with a generic text alias");
            let session = write_draft(TEXT, &original).unwrap();
            assert_eq!(read_plain_text().as_deref(), Some(TEXT));
            assert!(board.dataForType(&NSString::from_str(alias)).is_none());
            assert!(restore_if_owned(&original, &session));
            assert_eq!(snapshot().items, original.items);
        }
    });
}

#[test]
fn chromium_text_round_trips_without_pasting_its_source_metadata() {
    with_board(|board| {
        let url = "org.chromium.source-url";
        let frame = "org.chromium.internal.source-rfh-token";
        // Code copied in an Electron editor comes with the editor's own data.
        let custom = "org.chromium.web-custom-data";
        put(
            board,
            &[&[
                (url, b"https://example.test/"),
                (frame, b"\0\x01\xff"),
                (custom, b"\x20\0\0\0v\0s\0c\0o\0d\0e\0\xff"),
                ("public.html", b"<b>hello</b>"),
                (UTTI_PLAIN_TEXT, b"hello"),
            ]],
        );
        let original = draft_snapshot().expect("a normal browser text selection");
        let session = write_draft(TEXT, &original).unwrap();
        assert!(owns_write(&session));
        assert_eq!(read_plain_text().as_deref(), Some(TEXT));
        for ty in [url, frame, custom] {
            assert!(board.dataForType(&NSString::from_str(ty)).is_none());
        }
        assert!(restore_if_owned(&original, &session));
        assert_eq!(snapshot().items, original.items);
        for ty in [frame, custom] {
            let before = draft_snapshot().unwrap();
            replace_bytes(board, ty, b"updated");
            assert!(write_draft(TEXT, &before).is_err());
        }
    });
}

#[test]
fn chromium_metadata_does_not_authorize_protected_or_arbitrary_items() {
    with_board(|board| {
        for source in ["org.chromium.source-url", "org.chromium.web-custom-data"] {
            let source = (source, b"fixture".as_slice());
            put(board, &[&[source], &[(UTTI_PLAIN_TEXT, b"separate")]]);
            assert!(draft_snapshot().is_none());
            for marker in [
                UTTI_CONCEALED,
                UTTI_TRANSIENT,
                "org.chromium.private",
                "public.file-url",
            ] {
                put(
                    board,
                    &[&[source, (UTTI_PLAIN_TEXT, b"hello"), (marker, b"1")]],
                );
                let count = board.changeCount();
                assert!(draft_snapshot().is_none(), "{marker}");
                assert_eq!(board.changeCount(), count);
            }
        }
    });
}

#[test]
fn screenshot_representations_are_restored_but_not_delivered_with_a_draft() {
    with_board(|board| {
        let uikit = "com.apple.uikit.image";
        put(
            board,
            &[&[
                (uikit, b"opaque"),
                ("public.heic", b"heic"),
                ("public.jpeg", b"jpeg"),
                ("public.png", b"png"),
            ]],
        );
        let original = draft_snapshot().expect("a copied screenshot");
        let session = write_draft(TEXT, &original).unwrap();
        assert_eq!(read_plain_text().as_deref(), Some(TEXT));
        assert!(board.dataForType(&NSString::from_str(uikit)).is_none());
        assert!(restore_if_owned(&original, &session));
        assert_eq!(snapshot().items, original.items);
        replace_bytes(board, uikit, b"changed");
        assert!(write_draft(TEXT, &original).is_err());
    });
}

#[test]
fn an_image_tag_cannot_authorize_an_unrelated_or_private_item() {
    with_board(|board| {
        let uikit: (&str, &[u8]) = ("com.apple.uikit.image", b"opaque");
        let png: (&str, &[u8]) = ("public.png", b"png");
        put(board, &[&[uikit, (UTTI_PLAIN_TEXT, b"hello")], &[png]]);
        assert!(draft_snapshot().is_none());
        for marker in [
            UTTI_CONCEALED,
            UTTI_TRANSIENT,
            "com.apple.private",
            "public.file-url",
        ] {
            put(board, &[&[uikit, png, (marker, b"1")]]);
            assert!(draft_snapshot().is_none(), "{marker}");
        }
    });
}

#[test]
fn a_new_copy_before_or_after_writing_always_wins() {
    with_board(|_| {
        set_plain_text("Original");
        let before = draft_snapshot().unwrap();
        set_plain_text("Original");
        assert!(write_draft(TEXT, &before).is_err());
        let before = draft_snapshot().unwrap();
        let session = write_draft(TEXT, &before).unwrap();
        let next = write_tagged(TEXT).unwrap();
        assert_ne!(session.uuid, next.uuid);
        assert!(!owns_write(&session));
        assert!(!restore_if_owned(&before, &session));
        assert!(owns_write(&next));
        set_plain_text("New copy");
        assert!(!restore_if_owned(&before, &next));
        assert_eq!(read_plain_text().as_deref(), Some("New copy"));
    });
}

#[test]
fn unresolved_promise_is_not_an_empty_clipboard() {
    with_board(|board| {
        let ty = NSString::from_str(UTTI_PLAIN_TEXT);
        // SAFETY: a nil owner declares the type without a provider or data.
        let count = unsafe { board.declareTypes_owner(&NSArray::from_slice(&[&*ty]), None) };
        assert!(draft_snapshot().is_none());
        assert_eq!(board.changeCount(), count);
        assert!(board.dataForType(&ty).is_none());
    });
}

#[test]
fn an_in_place_text_change_loses_ownership_even_if_the_tag_survives() {
    with_board(|board| {
        let original = draft_snapshot().unwrap();
        let session = write_draft(TEXT, &original).unwrap();
        replace_bytes(board, UTTI_PLAIN_TEXT, b"new content");
        assert!(!owns_write(&session));
        assert!(!restore_if_owned(&original, &session));
        assert_eq!(read_plain_text().as_deref(), Some("new content"));
    });
}

#[test]
fn an_in_place_change_to_rich_content_invalidates_the_snapshot() {
    with_board(|board| {
        put(
            board,
            &[&[
                (UTTI_PLAIN_TEXT, b"hello"),
                ("public.html", b"<b>hello</b>"),
            ]],
        );
        let original = draft_snapshot().unwrap();
        replace_bytes(board, "public.html", b"<em>hello</em>");
        let newer = snapshot();
        assert!(write_draft(TEXT, &original).is_err());
        assert_eq!(snapshot().items, newer.items);
    });
}

#[test]
fn replacing_or_removing_the_tag_also_prevents_restore() {
    with_board(|board| {
        let before = draft_snapshot().unwrap();
        let session = write_draft(TEXT, &before).unwrap();
        replace_bytes(board, UTTI_SESSION, Uuid::new_v4().to_string().as_bytes());
        assert!(!owns_write(&session));
        assert!(!restore_if_owned(&before, &session));
        assert_eq!(read_plain_text().as_deref(), Some(TEXT));
    });
}

#[test]
fn directed_drafts_are_concealed_and_never_nest_but_copy_fallback_remains_usable() {
    with_board(|_| {
        let fallback = write_tagged("Explicit copy").unwrap();
        let before = draft_snapshot().unwrap();
        assert!(owns_write(&fallback));
        let session = write_draft(TEXT, &before).unwrap();
        assert!(draft_snapshot().is_none());
        assert!(restore_if_owned(&before, &session));
        assert_eq!(read_plain_text().as_deref(), Some("Explicit copy"));
        assert!(draft_snapshot().is_some());
    });
}

#[test]
fn protected_unknown_and_promised_formats_stay_untouched() {
    with_board(|board| {
        for marker in [
            UTTI_CONCEALED,
            UTTI_TRANSIENT,
            "com.apple.pasteboard.promised-file-url",
            "public.file-url",
            "com.keebye.fixture.unknown-format",
        ] {
            put(
                board,
                &[
                    &[(UTTI_PLAIN_TEXT, b"synthetic fixture")],
                    &[(marker, b"1")],
                ],
            );
            let count = board.changeCount();
            assert!(draft_snapshot().is_none(), "{marker}");
            assert!(write_draft(TEXT, &snapshot()).is_err(), "{marker}");
            assert_eq!(board.changeCount(), count);
            assert_eq!(read_plain_text().as_deref(), Some("synthetic fixture"));
        }
    });
}

#[test]
fn the_draft_limit_is_shared_by_all_items_and_representations() {
    with_board(|board| {
        let part = vec![0x31; MAX_DRAFT_BYTES / 2 + 1];
        put(
            board,
            &[&[("public.png", &part)], &[("public.jpeg", &part)]],
        );
        let count = board.changeCount();
        assert!(draft_snapshot().is_none());
        assert_eq!(board.changeCount(), count);
        assert_eq!(board.pasteboardItems().unwrap().count(), 2);
    });
}

#[test]
fn failed_draft_publication_rolls_back_empty_or_tagged_writes() {
    with_board(|board| {
        put(
            board,
            &[&[
                (UTTI_PLAIN_TEXT, b"prior"),
                ("public.html", b"<b>prior</b>"),
            ]],
        );
        for partially_published in [false, true] {
            let before = draft_snapshot().unwrap();
            let failed = write(TEXT, Some(&before), |pb, objects| {
                if partially_published {
                    assert!(pb.writeObjects(objects));
                }
                false
            });
            assert!(failed.is_err());
            assert_eq!(snapshot().items, before.items);
            assert!(draft_snapshot().is_some());
        }
    });
}

#[test]
fn failed_publication_cannot_erase_a_new_copy_or_in_place_replacement() {
    with_board(|_| {
        for same_generation in [false, true] {
            set_plain_text("prior");
            let before = draft_snapshot().unwrap();
            let failed = write(TEXT, Some(&before), |pb, objects| {
                if same_generation {
                    assert!(pb.writeObjects(objects));
                    replace_bytes(pb, UTTI_PLAIN_TEXT, b"new copy");
                } else {
                    put(pb, &[&[(UTTI_PLAIN_TEXT, b"new copy")]]);
                }
                false
            });
            assert!(failed.is_err());
            assert_eq!(read_plain_text().as_deref(), Some("new copy"));
        }
    });
}

#[test]
fn invalid_inputs_and_unrestorable_items_do_not_clear_the_board() {
    with_board(|board| {
        set_plain_text("prior");
        let before = draft_snapshot().unwrap();
        assert!(write_draft("unsafe\0text", &before).is_err());
        assert!(write_draft(&"x".repeat(MAX_DRAFT_BYTES + 1), &before).is_err());
        assert_eq!(read_plain_text().as_deref(), Some("prior"));
        let session = write_draft(TEXT, &before).unwrap();
        let invalid = PasteboardSnapshot {
            items: vec![vec![]],
            draft_count: None,
        };
        assert!(!restore_if_owned(&invalid, &session));
        assert_eq!(board.changeCount(), session.change_count);
        assert!(owns_write(&session));
        assert!(restore_if_owned(&before, &session));
    });
}

#[test]
fn a_new_copy_before_the_first_piece_or_between_pieces_wins() {
    with_board(|pb| {
        set_plain_text("Original");
        let before = generation();
        set_plain_text("Newer copy");
        assert!(write_piece("first", before, None, None).unwrap().is_none());
        assert_eq!(read_plain_text().as_deref(), Some("Newer copy"));

        let before = generation();
        let first = write_piece("first", before, None, None).unwrap().unwrap();
        let next = write_piece("next", before, Some(&first), None)
            .unwrap()
            .unwrap();
        assert_eq!(read_plain_text().as_deref(), Some("next"));
        replace_bytes(pb, UTTI_PLAIN_TEXT, b"Another copy");
        assert!(write_piece("third", before, Some(&next), None)
            .unwrap()
            .is_none());
        assert_eq!(read_plain_text().as_deref(), Some("Another copy"));
    });
}

#[test]
fn the_first_piece_preserves_an_in_place_copy_and_recovers_after_a_failed_write() {
    with_board(|pb| {
        set_plain_text("Initial");
        let initial = generation();
        let backup = snapshot();
        replace_bytes(pb, UTTI_PLAIN_TEXT, b"Replacement");
        assert!(write_piece("first", initial, None, Some(&backup))
            .unwrap()
            .is_none());
        assert_eq!(read_plain_text().as_deref(), Some("Replacement"));

        for published in [false, true] {
            let backup = snapshot();
            let failed = write_when(
                TEXT,
                Some(&backup),
                false,
                |_| true,
                |board, objects| {
                    if published {
                        assert!(board.writeObjects(objects));
                    }
                    false
                },
            );
            assert!(failed.is_err());
            assert_eq!(read_plain_text().as_deref(), Some("Replacement"));
        }
    });
}
