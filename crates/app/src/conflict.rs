//! A conflicted file and the version chosen for each of its blocks.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use giteneitor_core::{Choice, ConflictFile, Segment};

use crate::document::displayed;
use crate::ui::{ConflictChoice, ConflictRow, ConflictRowKind};

/// Lines shown at each end of the text between two conflicts. The rest is folded.
const EDGE: usize = 3;

pub struct Conflict {
    /// The file as it was read: if it is another one when saving, the choices are not about it.
    pub original: String,
    file: ConflictFile,
    choices: RefCell<Vec<Option<Choice>>>,
    /// The segments that are shown whole, and those that show their common ancestor.
    unfolded: RefCell<HashSet<usize>>,
    with_base: RefCell<HashSet<usize>>,
    /// Changes when there is something new to draw.
    version: Cell<u32>,
}

impl Conflict {
    /// `None` if the file has no conflict markers.
    pub fn new(text: String) -> Option<Self> {
        let file = ConflictFile::parse(&text, 7);
        let count = file.blocks().count();
        (count > 0).then(|| Self {
            original: text,
            file,
            choices: RefCell::new(vec![None; count]),
            unfolded: RefCell::default(),
            with_base: RefCell::default(),
            version: Cell::default(),
        })
    }

    pub fn count(&self) -> usize {
        self.choices.borrow().len()
    }

    pub fn chosen(&self) -> usize {
        self.choices.borrow().iter().flatten().count()
    }

    pub fn version(&self) -> u32 {
        self.version.get()
    }

    fn changed(&self) {
        self.version.set(self.version.get() + 1);
    }

    pub fn choose(&self, block: usize, choice: Option<Choice>) {
        if let Some(chosen) = self.choices.borrow_mut().get_mut(block) {
            *chosen = choice;
        }
        self.changed();
    }

    pub fn choose_all(&self, choice: Option<Choice>) {
        self.choices.borrow_mut().fill(choice);
        self.changed();
    }

    pub fn unfold(&self, segment: usize) {
        self.unfolded.borrow_mut().insert(segment);
        self.changed();
    }

    pub fn toggle_base(&self, segment: usize) {
        let mut with_base = self.with_base.borrow_mut();
        if !with_base.remove(&segment) {
            with_base.insert(segment);
        }
        self.changed();
    }

    /// The file with the chosen versions, once every block has one.
    pub fn resolved(&self) -> Option<String> {
        (self.chosen() == self.count()).then(|| self.file.resolved(&self.choices.borrow()))
    }

    /// The file as the rows of a list: the two versions of each block, line by line.
    pub fn rows(&self) -> Vec<ConflictRow> {
        let (choices, unfolded, with_base) = (self.choices.borrow(), self.unfolded.borrow(), self.with_base.borrow());
        let mut rows = Vec::new();
        let mut block_index = 0;
        for (index, segment) in self.file.segments.iter().enumerate() {
            let row = |kind| ConflictRow { kind, segment: index as i32, ..Default::default() };
            let block = match segment {
                Segment::Common(lines) => {
                    let line = |line: &String| ConflictRow { left: shown(line), ..row(ConflictRowKind::Common) };
                    let folded = lines.len().saturating_sub(EDGE * 2);
                    if folded > 1 && !unfolded.contains(&index) {
                        rows.extend(lines[..EDGE].iter().map(line));
                        rows.push(ConflictRow { count: folded as i32, ..row(ConflictRowKind::Fold) });
                        rows.extend(lines[lines.len() - EDGE..].iter().map(line));
                    } else {
                        rows.extend(lines.iter().map(line));
                    }
                    continue;
                }
                Segment::Conflict(block) => block,
            };
            let row = |kind| ConflictRow {
                block: block_index as i32,
                choice: match choices[block_index] {
                    None => ConflictChoice::None,
                    Some(Choice::Ours) => ConflictChoice::Ours,
                    Some(Choice::Theirs) => ConflictChoice::Theirs,
                    Some(Choice::Both) => ConflictChoice::Both,
                },
                ..row(kind)
            };
            let line = |lines: &[String], index: usize| {
                let text = lines.get(index).map(|line| shown(line)).unwrap_or_default();
                let number = lines.get(index).map(|_| (index + 1).to_string().into()).unwrap_or_default();
                (text, number)
            };
            let shows_base = with_base.contains(&index);
            rows.push(ConflictRow { has_base: block.base.is_some(), shows_base, ..row(ConflictRowKind::Block) });
            rows.push(ConflictRow {
                left: block.ours_label.as_str().into(),
                right: block.theirs_label.as_str().into(),
                ..row(ConflictRowKind::Sides)
            });
            // An empty version has a row that says so.
            let count = block.ours.len().max(block.theirs.len()).max(1);
            rows.extend((0..count).map(|index| {
                let ((left, left_number), (right, right_number)) =
                    (line(&block.ours, index), line(&block.theirs, index));
                ConflictRow {
                    left,
                    left_number,
                    right,
                    right_number,
                    left_empty: block.ours.is_empty() && index == 0,
                    right_empty: block.theirs.is_empty() && index == 0,
                    ..row(ConflictRowKind::Lines)
                }
            }));
            if let Some(base) = block.base.as_ref().filter(|_| shows_base) {
                rows.push(row(ConflictRowKind::Base));
                rows.extend((0..base.len().max(1)).map(|index| {
                    let (left, left_number) = line(base, index);
                    ConflictRow { left, left_number, left_empty: base.is_empty(), ..row(ConflictRowKind::BaseLine) }
                }));
            }
            rows.push(row(ConflictRowKind::End));
            block_index += 1;
        }
        rows
    }
}

fn shown(line: &str) -> slint::SharedString {
    let line = line.strip_suffix('\r').unwrap_or(line);
    displayed(line, 0, line.len()).into()
}
