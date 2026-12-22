//! A conflicted file and the version chosen for each of its blocks.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use giteneitor_core::{Choice, ConflictFile, Segment};

use crate::document::{displayed, visible};
use crate::ui::{ConflictChoice, ConflictRow, ConflictRowKind};

/// Lines shown at each end of the text between two conflicts. The rest is folded.
const EDGE: usize = 3;

pub struct Conflict {
    /// The file as it was read: if it is another one when saving, the choices are not about it.
    pub original: String,
    file: ConflictFile,
    /// In a rebase git calls "ours" the branch that the user's commits are moved to, and "theirs" the user's commits.
    /// The interface always shows the user's version as theirs: on the left and as "Mine".
    is_rebase: bool,
    choices: RefCell<Vec<Option<Choice>>>,
    /// The segments that are shown whole, and those that show their common ancestor.
    unfolded: RefCell<HashSet<usize>>,
    with_base: RefCell<HashSet<usize>>,
    /// Changes when there is something new to draw.
    version: Cell<u32>,
}

impl Conflict {
    /// `None` if the file has no conflict markers, or more lines like them: the versions could be cut in the wrong place.
    pub fn new(text: String, is_rebase: bool) -> Option<Self> {
        let file = ConflictFile::parse(&text, 7);
        let count = file.blocks().count();
        (count > 0 && !file.is_ambiguous).then(|| Self {
            original: text,
            file,
            is_rebase,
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

    /// What git calls the version that the user chose.
    fn choice(&self, choice: ConflictChoice) -> Option<Choice> {
        match choice {
            ConflictChoice::None => None,
            ConflictChoice::Both => Some(Choice::Both),
            ConflictChoice::Mine => Some(if self.is_rebase { Choice::Theirs } else { Choice::Ours }),
            ConflictChoice::Incoming => Some(if self.is_rebase { Choice::Ours } else { Choice::Theirs }),
        }
    }

    pub fn choose(&self, block: usize, choice: ConflictChoice) {
        if let Some(chosen) = self.choices.borrow_mut().get_mut(block) {
            *chosen = self.choice(choice);
        }
        self.changed();
    }

    pub fn choose_all(&self, choice: ConflictChoice) {
        self.choices.borrow_mut().fill(self.choice(choice));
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
                    Some(Choice::Both) => ConflictChoice::Both,
                    Some(choice) if (choice == Choice::Ours) != self.is_rebase => ConflictChoice::Mine,
                    Some(_) => ConflictChoice::Incoming,
                },
                ..row(kind)
            };
            let (mut mine, mut incoming) = ((&block.ours, &block.ours_label), (&block.theirs, &block.theirs_label));
            if self.is_rebase {
                std::mem::swap(&mut mine, &mut incoming);
            }
            let line = |lines: &[String], index: usize| {
                let text = lines.get(index).map(|line| shown(line)).unwrap_or_default();
                let number = lines.get(index).map(|_| (index + 1).to_string().into()).unwrap_or_default();
                (text, number)
            };
            let shows_base = with_base.contains(&index);
            rows.push(ConflictRow { has_base: block.base.is_some(), shows_base, ..row(ConflictRowKind::Block) });
            rows.push(ConflictRow {
                left: visible(mine.1).into(),
                right: visible(incoming.1).into(),
                ..row(ConflictRowKind::Sides)
            });
            // An empty version has a row that says so.
            let count = mine.0.len().max(incoming.0.len()).max(1);
            rows.extend((0..count).map(|index| {
                let ((left, left_number), (right, right_number)) = (line(mine.0, index), line(incoming.0, index));
                ConflictRow {
                    left,
                    left_number,
                    right,
                    right_number,
                    left_empty: mine.0.is_empty() && index == 0,
                    right_empty: incoming.0.is_empty() && index == 0,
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
