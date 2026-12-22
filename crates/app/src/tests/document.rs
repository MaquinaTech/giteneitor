use giteneitor_core::{DiffHunk, DiffLine, FileDiff, LineKind};

use crate::document::{Document, Kind, Position, Selection, byte_at, displayed, visible, width};

/// A document from lines that start with their sign, like in a diff.
fn document(lines: &[&str]) -> Document {
    let line = |line: &&str| DiffLine {
        kind: match &line[..1] {
            "+" => LineKind::Added,
            "-" => LineKind::Removed,
            "\\" => LineKind::NoNewline,
            _ => LineKind::Context,
        },
        text: line[1..].into(),
        old_number: Some(1),
        new_number: Some(12),
    };
    let hunk = DiffHunk { header: "@@ -1 +1 @@".into(), lines: lines.iter().map(line).collect(), ..Default::default() };
    Document::new(FileDiff { hunks: vec![hunk], ..Default::default() })
}

/// The changed part of each line, without the hunk's header.
fn changed(document: &Document) -> Vec<Option<&str>> {
    document.lines[1..]
        .iter()
        .map(|line| line.changed.map(|(from, to)| &line.text[from as usize..to as usize]))
        .collect()
}

#[test]
fn lines_of_a_diff() {
    let document = document(&[" a", "-b", "+c", "+\td", "\\ No newline at end of file"]);
    let kinds: Vec<Kind> = document.lines.iter().map(|line| line.kind).collect();
    assert_eq!(kinds, [Kind::Hunk, Kind::Context, Kind::Removed, Kind::Added, Kind::Added, Kind::Note]);
    assert_eq!((document.additions, document.deletions, document.max_number()), (2, 1, 12));
    assert_eq!(document.columns, " No newline at end of file".len());
}

#[test]
fn highlights_whole_words_that_changed() {
    let found = document(&["-import { formatPrice } from x;", "+import { formatCurrency } from x;"]);
    assert_eq!(changed(&found), [Some("formatPrice"), Some("formatCurrency")]);
    // Only added: nothing to mark in the old line.
    let found = document(&["-call(total)", "+call(total, currency)"]);
    assert_eq!(changed(&found), [None, Some(", currency")]);
    // Characters of several bytes.
    let found = document(&["-el año pasado fue", "+el niño pasado fue"]);
    assert_eq!(changed(&found), [Some("año"), Some("niño")]);
}

#[test]
fn does_not_highlight_lines_with_little_in_common() {
    assert_eq!(changed(&document(&["-        foo()", "+        bar(1)"])), [None, None]);
    assert_eq!(changed(&document(&["-", "+something"])), [None, None]);
    // Without a pair, and paired only with the lines right after.
    assert_eq!(changed(&document(&["-one two three", " x", "+one two four"])), [None, None, None]);
}

#[test]
fn finds_text() {
    let document = document(&[" let Total = total(total);", "+AÑO año", "-aaaa"]);
    let find = |text: &str| -> Vec<(usize, String)> {
        let found = document.find(text);
        found.iter().map(|found| (found.anchor.line, document.selected_text(found))).collect()
    };
    let found = |line: usize, texts: &[&str]| -> Vec<_> { texts.iter().map(|text| (line, text.to_string())).collect() };
    assert_eq!(find("total"), found(1, &["Total", "total", "total"]));
    assert_eq!(find("(TOTAL)"), found(1, &["(total)"]));
    assert_eq!(find("año"), found(2, &["AÑO", "año"]));
    assert_eq!(find("aa"), found(3, &["aa", "aa"]), "they do not overlap");
    assert_eq!(find("@@"), found(0, &["@@", "@@"]));
    assert!(find("").is_empty() && find("totals").is_empty() && find("aaaaa").is_empty());
}

#[test]
fn columns_of_tabs_and_wide_characters() {
    assert_eq!(width("a\tb"), 5);
    assert_eq!(width("日本"), 4);
    // An accent that combines with the previous letter takes no place.
    assert_eq!(width("e\u{301}"), 1);
    assert_eq!(displayed("a\tb\t", 0, 4), "a   b   ");
    // The tab stops count from the start of the line, not of the part.
    assert_eq!(displayed("ab\tc", 2, 4), "  c");
}

#[test]
fn byte_under_a_column() {
    assert_eq!(byte_at("abc", 0.4), 0);
    assert_eq!(byte_at("abc", 0.6), 1);
    assert_eq!(byte_at("abc", 9.0), 3);
    assert_eq!(byte_at("abc", -3.0), 0);
    assert_eq!(byte_at("日本", 1.9), 3);
    assert_eq!(byte_at("\tx", 1.0), 0);
    assert_eq!(byte_at("\tx", 3.0), 1);
}

#[test]
fn selects_text_in_any_direction() {
    let document = document(&["-one", "+\ttwo", " three"]);
    let (start, end) = (Position { line: 1, byte: 1 }, Position { line: 3, byte: 2 });
    for selection in [Selection { anchor: start, focus: end }, Selection { anchor: end, focus: start }] {
        assert_eq!(document.selected_text(&selection), "ne\n\ttwo\nth");
        assert_eq!(selection.in_line(0, 5), None);
        assert_eq!(selection.in_line(2, 4), Some((0, 4, true)));
        assert_eq!(selection.in_line(3, 5), Some((0, 2, false)));
    }
    assert_eq!(document.selected_text(&Selection { anchor: start, focus: start }), "");
}

#[test]
fn positions_outside_the_text() {
    let document = document(&[" one"]);
    assert_eq!(document.position(-1, 3.0), Position::default());
    assert_eq!(document.position(1, 99.0), Position { line: 1, byte: 3 });
    assert_eq!(document.position(50, 0.0), document.end());
    // A document without lines.
    let empty = Document::new(FileDiff::default());
    assert_eq!(empty.position(3, 3.0), Position::default());
    assert_eq!(empty.word(Position::default()), Selection::default());
}

#[test]
fn selects_a_word() {
    let document = document(&[" let año_1 = f(x);", " "]);
    let word = |byte| document.selected_text(&document.word(Position { line: 1, byte }));
    assert_eq!(word(5), "año_1");
    assert_eq!(word(0), "let");
    assert_eq!(word(3), " ");
    assert_eq!(word(16), ");");
    // The end of the line belongs to its last character.
    assert_eq!(word(document.lines[1].text.len()), ");");
    assert_eq!(document.selected_text(&document.word(Position { line: 2, byte: 0 })), "");
}

/// Code that hides something, or that is read in another order, shows it.
#[test]
fn hidden_characters_are_shown() {
    let text = "a\rb\u{202e}c\u{200b}d";
    assert_eq!(displayed(text, 0, text.len()), "a<U+000D>b<U+202E>c<U+200B>d");
    assert_eq!(width(text), 28);
    assert_eq!(byte_at(text, 9.0), 2);
    // Tabs stop after them, and what some languages and emoji need is left alone.
    assert_eq!(displayed("\r\tx", 0, 3), "<U+000D>    x");
    assert_eq!(displayed("👩\u{200d}💻é", 0, 13), "👩\u{200d}💻é");
    assert_eq!(visible("a\nb\tc\u{2066}.txt"), "a<U+000A>b<U+0009>c<U+2066>.txt");
    assert_eq!(visible("a\u{3164}b\u{e0101}❤\u{fe0f}"), "a<U+3164>b<U+E0101>❤\u{fe0f}");
}

#[test]
fn a_block_is_what_was_read() {
    let text = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@ fn a()\n one\n-two\n+2\n three\n\
                @@ -9 +9 @@\n-nine\n+9\n\\ No newline at end of file\n";
    let diff = giteneitor_core::parse_diff(text.as_bytes()).remove(0);
    let document = Document::new(diff.clone());
    for (number, hunk) in diff.hunks.iter().enumerate() {
        assert_eq!(document.hunk(number).as_ref(), Some(hunk));
    }
    assert_eq!(document.hunk(2), None);
}

#[test]
fn what_a_comment_is_about() {
    let text = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,4 +1,3 @@\n one\n-two\n-2\n+new\n three\n";
    let document = Document::new(giteneitor_core::parse_diff(text.as_bytes()).remove(0));
    // The header, one, -two, -2, +new and three.
    let place = |from, to| document.place(from, to).map(|place| (place.is_old, place.start, place.end, place.code));
    assert_eq!(place(0, 0), None);
    assert_eq!(place(1, 1), Some((false, 1, 1, "one".to_owned())));
    assert_eq!(place(2, 3), Some((true, 2, 3, "two\n2".to_owned())));
    assert_eq!(place(1, 5), Some((false, 1, 3, "one\nnew\nthree".to_owned())));
    assert_eq!(place(9, 12), None);
}
