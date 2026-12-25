//! Undo/redo history integrity: the snapshots a session keeps must restore exactly the
//! document and selection they were taken from, in order, and an abandoned or cancelled
//! future must never come back. Original synthetic cases; no fixture files.

use wordcraft_doc::{Document, Pos, StoryRef};
use wordcraft_engine::{Selection, Session, UNDO_LIST_MAX, io};

fn session(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn text(s: &Session) -> String {
    s.doc.plain_text(StoryRef::Body).trim_end_matches('\n').to_string()
}

/// Checkpoint, then replace the document: one undo step from the old text to the new.
fn step(s: &mut Session, label: &str, next: &str) {
    assert!(s.checkpoint(label), "checkpoint {label} should take a step");
    s.doc = Document::from_text(next);
}

#[test]
fn empty_history_undo_and_redo_are_noops() {
    let mut s = session("base text");
    s.sel = Selection::caret(Pos::body(0, 4));
    assert!(!s.can_undo());
    assert!(!s.can_redo());
    assert_eq!(s.undo_depth(), 0);
    assert_eq!(s.undo_label(), None);
    assert_eq!(s.redo_label(), None);
    assert!(s.undo_labels().is_empty());
    assert!(s.undo_history().is_empty());
    assert!(!s.undo());
    assert!(!s.redo());
    assert_eq!(s.undo_steps(3), 0);
    assert_eq!(text(&s), "base text");
    assert_eq!(s.sel, Selection::caret(Pos::body(0, 4)));
}

#[test]
fn undo_redo_round_trip_restores_text_selection_and_labels() {
    let mut s = session("base text");
    s.sel = Selection::caret(Pos::body(0, 4));
    step(&mut s, "First", "first text");
    s.sel = Selection::caret(Pos::body(0, 5));
    step(&mut s, "Second", "second text");
    s.sel = Selection::caret(Pos::body(0, 6));
    assert_eq!(s.undo_depth(), 2);
    assert_eq!(s.undo_label(), Some("Second"));
    assert_eq!(s.undo_labels(), ["Second", "First"]);

    assert!(s.undo());
    assert_eq!(text(&s), "first text");
    assert_eq!(s.sel, Selection::caret(Pos::body(0, 5)));
    assert_eq!(s.undo_label(), Some("First"));
    assert_eq!(s.redo_label(), Some("Second"));

    assert!(s.undo());
    assert_eq!(text(&s), "base text");
    assert_eq!(s.sel, Selection::caret(Pos::body(0, 4)));
    assert!(!s.can_undo());
    assert!(s.can_redo());

    assert!(s.redo());
    assert_eq!(text(&s), "first text");
    assert_eq!(s.sel, Selection::caret(Pos::body(0, 5)));
    assert!(s.redo());
    assert_eq!(text(&s), "second text");
    assert_eq!(s.sel, Selection::caret(Pos::body(0, 6)));
    assert!(!s.can_redo());
    assert_eq!(s.undo_labels(), ["Second", "First"]);
}

#[test]
fn branching_edit_after_undo_clears_the_abandoned_redo_future() {
    let mut s = session("base");
    step(&mut s, "First", "first");
    step(&mut s, "Second", "second");
    assert!(s.undo());
    assert_eq!(text(&s), "first");
    assert!(s.can_redo());

    step(&mut s, "Branch", "branch");
    assert!(!s.can_redo(), "a new edit must drop the undone future");
    assert_eq!(s.redo_label(), None);
    assert!(!s.redo());
    assert_eq!(text(&s), "branch");

    assert!(s.undo());
    assert_eq!(text(&s), "first");
    assert!(s.undo());
    assert_eq!(text(&s), "base");
    assert!(s.redo());
    assert_eq!(text(&s), "first");
    assert!(s.redo());
    assert_eq!(text(&s), "branch", "redo replays the branch, never the abandoned edit");
}

#[test]
fn typing_checkpoints_coalesce_until_the_group_is_closed() {
    let mut s = session("base");
    assert!(s.checkpoint("Typing"));
    s.doc = Document::from_text("a");
    assert!(!s.checkpoint("Typing"), "typing already in an open step is not a new step");
    s.doc = Document::from_text("ab");
    assert_eq!(s.undo_depth(), 1);
    assert!(s.typing_open());

    s.close_typing();
    assert!(!s.typing_open());
    assert!(s.checkpoint("Typing"), "typing after the group closed starts a new step");
    s.doc = Document::from_text("abc");
    assert_eq!(s.undo_depth(), 2);

    assert!(s.undo());
    assert_eq!(text(&s), "ab");
    assert!(s.undo());
    assert_eq!(text(&s), "base", "the whole first typing group undoes in one step");
    assert!(s.redo());
    assert_eq!(text(&s), "ab");
    assert!(s.redo());
    assert_eq!(text(&s), "abc");
}

#[test]
fn undo_steps_beyond_depth_undoes_all_and_redo_replays_in_order() {
    let mut s = session("base");
    step(&mut s, "One", "one");
    step(&mut s, "Two", "two");
    step(&mut s, "Three", "three");

    assert_eq!(s.undo_steps(0), 0);
    assert_eq!(text(&s), "three");
    assert_eq!(s.undo_steps(99), 3, "more steps than the depth undoes everything and reports the real count");
    assert_eq!(text(&s), "base");
    assert_eq!(s.undo_steps(1), 0);
    assert_eq!(text(&s), "base");

    for expected in ["one", "two", "three"] {
        assert!(s.redo());
        assert_eq!(text(&s), expected, "redo replays oldest undone step first");
    }
    assert!(!s.can_redo());
}

#[test]
fn merge_undo_since_collapses_a_gesture_into_one_step() {
    let mut s = session("base");
    step(&mut s, "Setup", "ready");
    let mark = s.undo_mark();
    step(&mut s, "Drag", "drag 1");
    step(&mut s, "Drag", "drag 2");
    step(&mut s, "Drag", "drag 3");
    assert_eq!(s.undo_depth(), 4);

    s.merge_undo_since(mark);
    assert_eq!(s.undo_depth(), 2, "the gesture keeps only its first step, above the steps before the mark");
    assert_eq!(s.undo_label(), Some("Drag"));

    assert!(s.undo());
    assert_eq!(text(&s), "ready", "one Undo leaves the whole gesture, not its last frame");
    assert!(s.redo());
    assert_eq!(text(&s), "drag 3", "Redo returns to the gesture's final state");
    assert!(s.undo());
    assert_eq!(text(&s), "ready");
    assert!(s.undo());
    assert_eq!(text(&s), "base");

    // Merging at the current mark, with nothing recorded since, changes nothing.
    let mut s = session("base");
    step(&mut s, "Only", "only");
    s.merge_undo_since(s.undo_mark());
    assert_eq!(s.undo_depth(), 1);
    assert!(s.undo());
    assert_eq!(text(&s), "base");
}

#[test]
fn revert_since_restores_the_mark_and_leaves_no_redo_trace() {
    let mut s = session("base");
    step(&mut s, "Setup", "ready");
    let mark = s.undo_mark();
    step(&mut s, "Gesture", "gesture 1");
    step(&mut s, "Gesture", "gesture 2");

    s.revert_since(mark);
    assert_eq!(text(&s), "ready", "a cancelled gesture returns to the document at the mark");
    assert_eq!(s.undo_depth(), 1);
    assert!(!s.can_redo(), "the cancelled steps must not be redoable");
    assert!(!s.redo());
    assert_eq!(text(&s), "ready");

    // Reverting again at the same mark is a no-op, and earlier history still works.
    s.revert_since(mark);
    assert_eq!(text(&s), "ready");
    assert!(s.undo());
    assert_eq!(text(&s), "base");
    assert!(s.redo());
    assert_eq!(text(&s), "ready");
}

#[test]
fn reset_history_drops_undo_and_redo_but_keeps_the_document() {
    let mut s = session("base");
    step(&mut s, "First", "first");
    step(&mut s, "Second", "second");
    assert!(s.undo());
    assert!(s.can_undo() && s.can_redo());

    s.reset_history();
    assert_eq!(text(&s), "first", "dropping history must not change the document");
    assert!(!s.can_undo());
    assert!(!s.can_redo());
    assert_eq!(s.undo_depth(), 0);
    assert_eq!(s.undo_label(), None);
    assert_eq!(s.redo_label(), None);
    assert!(!s.undo());
    assert!(!s.redo());
    assert_eq!(text(&s), "first");

    // History is usable again after a reset.
    step(&mut s, "After reset", "after reset");
    assert!(s.undo());
    assert_eq!(text(&s), "first");
    assert!(s.redo());
    assert_eq!(text(&s), "after reset");
}

#[test]
fn undo_list_is_newest_first_and_capped_but_labels_keep_every_step() {
    let mut s = session("base");
    let steps = UNDO_LIST_MAX + 3;
    for i in 0..steps {
        step(&mut s, &format!("step-{i}"), &format!("text {i}"));
    }
    let newest = format!("step-{}", steps - 1);
    let oldest_shown = format!("step-{}", steps - UNDO_LIST_MAX);

    let list = s.undo_history();
    assert_eq!(list.len(), UNDO_LIST_MAX, "the Undo button's list is capped");
    assert_eq!(list.first().copied(), Some(newest.as_str()));
    assert_eq!(list.last().copied(), Some(oldest_shown.as_str()));

    let labels = s.undo_labels();
    assert_eq!(labels.len(), steps, "the full label list is not capped with the button list");
    assert_eq!(labels.first().map(String::as_str), Some(newest.as_str()));
    assert_eq!(labels.last().map(String::as_str), Some("step-0"));
}

#[test]
fn history_eviction_keeps_the_newest_steps_undoable() {
    let mut s = session("base");
    let mut previous_depth = 0;
    let mut last = 0;
    for i in 0..2_000 {
        step(&mut s, "Step", &format!("text {i}"));
        last = i;
        if s.undo_depth() == previous_depth {
            break;
        }
        previous_depth = s.undo_depth();
    }
    assert!(s.undo_mark() > s.undo_depth() as u64, "depth plateaus by evicting oldest steps (mark {}, depth {})", s.undo_mark(), s.undo_depth());
    assert!(s.can_undo());
    assert!(s.undo());
    assert_eq!(text(&s), format!("text {}", last - 1), "the newest step still undoes after eviction");

    let depth = s.undo_depth();
    assert_eq!(s.undo_steps(depth + 10), depth);
    assert!(!s.can_undo());
    assert_ne!(text(&s), "base", "evicted snapshots are gone: undoing everything cannot reach the first document");
}

#[test]
fn saved_bytes_follow_undo_and_redo_and_saving_keeps_history() {
    let mut s = session("Halo — dunia\nBaris kedua");
    step(&mut s, "Replace", "Dokumen pengganti");
    assert!(s.undo());

    let depth = s.undo_depth();
    let bytes = io::save_bytes("history.docx", &s.doc).unwrap();
    let reopened = io::open_bytes("history.docx", &bytes).unwrap();
    let saved = reopened.plain_text(StoryRef::Body);
    assert_eq!(saved.trim_end_matches('\n'), "Halo — dunia\nBaris kedua", "saving after Undo writes the restored document");
    assert_eq!(s.undo_depth(), depth, "saving must not consume or add history");
    assert!(s.can_redo(), "saving must not drop the redo future");

    // A second save/load of the reopened document keeps the same text.
    let bytes = io::save_bytes("history.docx", &reopened).unwrap();
    let reopened = io::open_bytes("history.docx", &bytes).unwrap();
    let saved = reopened.plain_text(StoryRef::Body);
    assert_eq!(saved.trim_end_matches('\n'), "Halo — dunia\nBaris kedua");

    assert!(s.redo());
    let bytes = io::save_bytes("history.docx", &s.doc).unwrap();
    let reopened = io::open_bytes("history.docx", &bytes).unwrap();
    let saved = reopened.plain_text(StoryRef::Body);
    assert_eq!(saved.trim_end_matches('\n'), "Dokumen pengganti", "saving after Redo writes the redone document");
}
