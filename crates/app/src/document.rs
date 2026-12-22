//! A diff ready to draw, and its text selection.

use giteneitor_core::{DiffHunk, DiffLine, FileDiff, LineKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Added,
    Removed,
    Hunk,
    Note,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub text: Box<str>,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
    /// The part (in bytes) that changed against a similar line that it replaced, or was replaced by.
    pub changed: Option<(u32, u32)>,
}

/// The lines of a diff, hunk headers included. It is built away from the interface's thread.
#[derive(Debug, PartialEq, Eq)]
pub struct Document {
    pub lines: Vec<Line>,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    pub is_too_large: bool,
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    pub is_mode_change_only: bool,
    /// Columns of the longest line.
    pub columns: usize,
}

/// Word highlights are skipped in bigger diffs, which nobody reads line by line anyway.
const MAX_HIGHLIGHTED_LINES: usize = 20_000;
const MAX_HIGHLIGHTED_CHARACTERS: usize = 1_000;

impl Document {
    pub fn new(diff: FileDiff) -> Self {
        let (additions, deletions) = (diff.additions(), diff.deletions());
        let is_mode_change_only = diff.is_mode_change_only();
        let mut lines = Vec::with_capacity(diff.hunks.iter().map(|hunk| hunk.lines.len() + 1).sum());
        for hunk in diff.hunks {
            lines.push(Line {
                kind: Kind::Hunk,
                text: hunk.header.into(),
                old_number: None,
                new_number: None,
                changed: None,
            });
            lines.extend(hunk.lines.into_iter().map(|line| Line {
                kind: match line.kind {
                    LineKind::Context => Kind::Context,
                    LineKind::Added => Kind::Added,
                    LineKind::Removed => Kind::Removed,
                    LineKind::NoNewline => Kind::Note,
                },
                text: line.text.into(),
                old_number: line.old_number,
                new_number: line.new_number,
                changed: None,
            }));
        }
        if lines.len() <= MAX_HIGHLIGHTED_LINES {
            highlight(&mut lines);
        }
        Self {
            additions,
            deletions,
            is_binary: diff.is_binary,
            is_too_large: diff.is_too_large,
            old_mode: diff.old_mode,
            new_mode: diff.new_mode,
            is_mode_change_only,
            columns: lines.iter().map(|line| width(&line.text)).max().unwrap_or(0),
            lines,
        }
    }

    /// The lines of the screen where a block starts.
    pub fn hunks(&self) -> impl Iterator<Item = usize> {
        self.lines.iter().enumerate().filter(|(_, line)| line.kind == Kind::Hunk).map(|(index, _)| index)
    }

    /// Block `number`, as it was read.
    pub fn hunk(&self, number: usize) -> Option<DiffHunk> {
        let start = self.hunks().nth(number)?;
        let mut hunk = DiffHunk::from_header(&self.lines[start].text)?;
        for line in self.lines[start + 1..].iter().take_while(|line| line.kind != Kind::Hunk) {
            hunk.lines.push(DiffLine {
                kind: match line.kind {
                    Kind::Added => LineKind::Added,
                    Kind::Removed => LineKind::Removed,
                    Kind::Note => LineKind::NoNewline,
                    Kind::Context | Kind::Hunk => LineKind::Context,
                },
                text: line.text.to_string(),
                old_number: line.old_number,
                new_number: line.new_number,
            });
        }
        Some(hunk)
    }

    pub fn max_number(&self) -> u32 {
        self.lines.iter().flat_map(|line| [line.old_number, line.new_number]).flatten().max().unwrap_or(0)
    }
}

/// Pairs each block of removed lines with the added lines right after it, line by line, and marks what changed.
fn highlight(lines: &mut [Line]) {
    let mut index = 0;
    while index < lines.len() {
        let run = |start: usize, kind: Kind| lines[start..].iter().take_while(|line| line.kind == kind).count();
        let removed = run(index, Kind::Removed);
        if removed == 0 {
            index += 1;
            continue;
        }
        let added = run(index + removed, Kind::Added);
        for offset in 0..removed.min(added) {
            let (old, new) = (index + offset, index + removed + offset);
            if let Some((in_old, in_new)) = changed_parts(&lines[old].text, &lines[new].text) {
                lines[old].changed = in_old;
                lines[new].changed = in_new;
            }
        }
        index += removed + added;
    }
}

type Part = Option<(u32, u32)>;

/// What is left of two lines after their common start and end, widened to whole words. `None` if they have so little in
/// common that it would not help: the whole line changed.
fn changed_parts(old: &str, new: &str) -> Option<(Part, Part)> {
    let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    if old.len().max(new.len()) > MAX_HIGHLIGHTED_CHARACTERS || old == new {
        return None;
    }
    let shorter = old.len().min(new.len());
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old.iter().rev().zip(new.iter().rev()).take(shorter - prefix).take_while(|(a, b)| a == b).count();
    // Leading indentation is not a similarity.
    let indentation = old.iter().take_while(|character| matches!(character, ' ' | '\t')).count();
    if shorter == 0 || prefix + suffix - indentation.min(prefix) < (shorter / 3).max(3) {
        return None;
    }
    Some((widened(&old, prefix, old.len() - suffix), widened(&new, prefix, new.len() - suffix)))
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Grows a range of characters so that it never cuts a word in two, and turns it into bytes. `None` if it is empty.
fn widened(line: &[char], mut start: usize, mut end: usize) -> Part {
    if start >= end {
        return None;
    }
    while start > 0 && is_word(line[start - 1]) && is_word(line[start]) {
        start -= 1;
    }
    while end < line.len() && is_word(line[end - 1]) && is_word(line[end]) {
        end += 1;
    }
    let bytes = |characters: &[char]| characters.iter().map(|character| character.len_utf8() as u32).sum::<u32>();
    let from = bytes(&line[..start]);
    Some((from, from + bytes(&line[start..end])))
}

const TAB: usize = 4;

/// Characters that would be invisible, or would show the text in an order that is not the one of the file, are drawn as
/// their code: `<U+202E>`. Line ends and tabs are not among them, nor the joiners that some languages and emoji need.
fn is_hidden(character: char) -> bool {
    match character {
        '\t' | '\n' => false,
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'
        | '\u{1160}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180e}'
        | '\u{200b}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{3164}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}' => true,
        _ => character.is_control(),
    }
}

fn code_of(character: char) -> String {
    format!("<U+{:04X}>", u32::from(character))
}

/// A name or another short text in a single line, without hidden characters.
pub fn visible(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        if is_hidden(character) || matches!(character, '\t' | '\n') {
            result.push_str(&code_of(character));
        } else {
            result.push(character);
        }
    }
    result
}

/// Columns that a character takes in the code font when it starts at `column`.
fn columns_of(character: char, column: usize) -> usize {
    match character {
        '\t' => TAB - column % TAB,
        _ if is_hidden(character) => code_of(character).len(),
        '\u{300}'..='\u{36f}' | '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' => 0,
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}

pub fn width(text: &str) -> usize {
    text.chars().fold(0, |column, character| column + columns_of(character, column))
}

/// `text[from..to]` as it is drawn: tabs become spaces up to the next stop, and hidden characters their code.
pub fn displayed(text: &str, from: usize, to: usize) -> String {
    let mut column = width(&text[..from]);
    let mut result = String::with_capacity(to - from);
    for character in text[from..to].chars() {
        let columns = columns_of(character, column);
        if character == '\t' {
            result.extend(std::iter::repeat_n(' ', columns));
        } else if is_hidden(character) {
            result.push_str(&code_of(character));
        } else {
            result.push(character);
        }
        column += columns;
    }
    result
}

/// The byte of `text` nearest to a (fractional) column.
pub fn byte_at(text: &str, target: f32) -> usize {
    let mut column = 0;
    for (byte, character) in text.char_indices() {
        let columns = columns_of(character, column);
        if target < column as f32 + columns as f32 / 2.0 {
            return byte;
        }
        column += columns;
    }
    text.len()
}

/// A place in the text: a line and a byte in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: usize,
    pub byte: usize,
}

/// Selected text: from where the mouse was pressed to where it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    pub focus: Position,
}

impl Selection {
    pub fn range(&self) -> (Position, Position) {
        (self.anchor.min(self.focus), self.anchor.max(self.focus))
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    /// The selected bytes of `line`, and whether the selection goes on after it.
    pub fn in_line(&self, line: usize, length: usize) -> Option<(usize, usize, bool)> {
        let (start, end) = self.range();
        if self.is_empty() || line < start.line || line > end.line {
            return None;
        }
        let from = if line == start.line { start.byte } else { 0 };
        let to = if line == end.line { end.byte } else { length };
        Some((from, to, line < end.line))
    }
}

impl Document {
    /// The place in the text under a line and column of the screen, which may be outside.
    pub fn position(&self, line: i32, column: f32) -> Position {
        if line < 0 {
            return Position::default();
        }
        match self.lines.get(line as usize) {
            Some(found) => Position { line: line as usize, byte: byte_at(&found.text, column) },
            None => self.end(),
        }
    }

    pub fn end(&self) -> Position {
        let line = self.lines.len().saturating_sub(1);
        Position { line, byte: self.lines.last().map_or(0, |line| line.text.len()) }
    }

    /// The word, or the run of equal kind, at `position`.
    pub fn word(&self, position: Position) -> Selection {
        let Some(line) = self.lines.get(position.line) else { return Selection::default() };
        let text = &line.text;
        let Some(first) = text[position.byte..].chars().next().or_else(|| text.chars().next_back()) else {
            return Selection { anchor: position, focus: position };
        };
        let same = |character: &char| {
            if is_word(first) {
                is_word(*character)
            } else {
                character.is_whitespace() == first.is_whitespace() && !is_word(*character)
            }
        };
        let before: usize = text[..position.byte].chars().rev().take_while(same).map(char::len_utf8).sum();
        let after: usize = text[position.byte..].chars().take_while(same).map(char::len_utf8).sum();
        let at = |byte| Position { line: position.line, byte };
        Selection { anchor: at(position.byte - before), focus: at(position.byte + after) }
    }

    /// Every place where `text` is, in order and whatever its case.
    pub fn find(&self, text: &str) -> Vec<Selection> {
        let lower = |character: char| character.to_lowercase();
        let wanted: Vec<char> = text.chars().flat_map(lower).collect();
        let Some(first) = wanted.first() else { return Vec::new() };
        // Where the text ends if it is at the start of `rest`.
        let matches = |rest: &str| {
            let mut wanted = wanted.iter();
            for (byte, character) in rest.char_indices() {
                if wanted.as_slice().is_empty() {
                    return Some(byte);
                }
                if !lower(character).all(|character| wanted.next() == Some(&character)) {
                    return None;
                }
            }
            wanted.as_slice().is_empty().then_some(rest.len())
        };
        let mut found = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            let mut next = 0;
            for (byte, character) in line.text.char_indices() {
                if byte < next || lower(character).next().as_ref() != Some(first) {
                    continue;
                }
                if let Some(length) = matches(&line.text[byte..]) {
                    next = byte + length;
                    let at = |byte| Position { line: index, byte };
                    found.push(Selection { anchor: at(byte), focus: at(next) });
                }
            }
        }
        found
    }

    /// The selected code, as it is in the file (without numbers or signs, and with its tabs).
    pub fn selected_text(&self, selection: &Selection) -> String {
        let (start, end) = selection.range();
        let mut text = String::new();
        for (index, line) in self.lines.iter().enumerate().take(end.line + 1).skip(start.line) {
            if let Some((from, to, goes_on)) = selection.in_line(index, line.text.len()) {
                text.push_str(&line.text[from..to]);
                if goes_on {
                    text.push('\n');
                }
            }
        }
        text
    }
}
