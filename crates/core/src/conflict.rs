/// A file with conflict markers, split into common stretches and conflicted blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictFile {
    pub segments: Vec<Segment>,
    /// The original file ended with a newline.
    pub ends_with_newline: bool,
    /// There are more lines like the markers, such as a Markdown title underlined with `=======`: where each version
    /// ends is a guess.
    pub is_ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Common(Vec<String>),
    Conflict(ConflictBlock),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConflictBlock {
    pub ours: Vec<String>,
    pub base: Option<Vec<String>>,
    pub theirs: Vec<String>,
    pub ours_label: String,
    pub theirs_label: String,
    /// The lines as they were, markers included, to leave the block unresolved.
    pub original_lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    Ours,
    Theirs,
    /// Our version first, then theirs.
    Both,
}

impl ConflictBlock {
    pub fn lines(&self, choice: Choice) -> impl Iterator<Item = &String> {
        let ours = if choice == Choice::Theirs { &[][..] } else { &self.ours };
        let theirs = if choice == Choice::Ours { &[][..] } else { &self.theirs };
        ours.iter().chain(theirs)
    }
}

impl ConflictFile {
    pub fn blocks(&self) -> impl Iterator<Item = &ConflictBlock> {
        self.segments.iter().filter_map(|segment| match segment {
            Segment::Conflict(block) => Some(block),
            Segment::Common(_) => None,
        })
    }

    /// Builds the resolved file with one choice per block (in order). Blocks without a choice keep their original
    /// markers.
    pub fn resolved(&self, choices: &[Option<Choice>]) -> String {
        let mut lines: Vec<&str> = Vec::new();
        let mut choices = choices.iter();
        for segment in &self.segments {
            match segment {
                Segment::Common(common) => lines.extend(common.iter().map(String::as_str)),
                Segment::Conflict(block) => match choices.next().copied().flatten() {
                    Some(choice) => lines.extend(block.lines(choice).map(String::as_str)),
                    None => lines.extend(block.original_lines.iter().map(String::as_str)),
                },
            }
        }
        let mut text = lines.join("\n");
        if self.ends_with_newline && !lines.is_empty() {
            text.push('\n');
        }
        text
    }

    /// Reads `<<<<<<<`, `|||||||` (diff3/zdiff3), `=======` and `>>>>>>>` markers.
    ///
    /// A marker is exactly `marker_size` characters (git's `conflict-marker-size`, 7 by default) followed by the end of
    /// the line or a space and a label. Longer runs, such as a Markdown `==========` underline or the longer inner
    /// markers git writes into a recursive merge base, are content.
    pub fn parse(text: &str, marker_size: usize) -> Self {
        #[derive(PartialEq)]
        enum Section {
            Ours,
            Base,
            Theirs,
        }

        let ends_with_newline = text.ends_with('\n');
        let text = text.strip_suffix('\n').unwrap_or(text);
        let label = |line: &str| line[marker_size..].trim().to_owned();
        let mut segments = Vec::new();
        let mut common: Vec<String> = Vec::new();
        let mut open: Option<ConflictBlock> = None;
        let mut section = Section::Ours;

        for line in text.split('\n') {
            let Some(block) = &mut open else {
                if is_marker(line, b'<', marker_size, true) {
                    if !common.is_empty() {
                        segments.push(Segment::Common(std::mem::take(&mut common)));
                    }
                    open = Some(ConflictBlock {
                        ours_label: label(line),
                        original_lines: vec![line.to_owned()],
                        ..Default::default()
                    });
                    section = Section::Ours;
                } else {
                    common.push(line.to_owned());
                }
                continue;
            };
            block.original_lines.push(line.to_owned());
            if section == Section::Ours && is_marker(line, b'|', marker_size, true) {
                block.base = Some(Vec::new());
                section = Section::Base;
            } else if section != Section::Theirs && is_marker(line, b'=', marker_size, false) {
                section = Section::Theirs;
            } else if section == Section::Theirs && is_marker(line, b'>', marker_size, true) {
                block.theirs_label = label(line);
                segments.extend(open.take().map(Segment::Conflict));
            } else {
                let lines = match section {
                    Section::Ours => &mut block.ours,
                    Section::Base => block.base.get_or_insert_default(),
                    Section::Theirs => &mut block.theirs,
                };
                lines.push(line.to_owned());
            }
        }
        let mut is_ambiguous = open.is_some();
        // Unclosed markers are plain text.
        if let Some(unfinished) = open {
            common.extend(unfinished.original_lines);
        }
        if !common.is_empty() {
            segments.push(Segment::Common(common));
        }
        let has = |lines: &[String], markers: &[u8]| {
            lines.iter().any(|line| markers.iter().any(|&marker| is_marker(line, marker, marker_size, marker != b'=')))
        };
        is_ambiguous |= segments.iter().any(|segment| match segment {
            Segment::Common(lines) => has(lines, b"<>"),
            Segment::Conflict(block) => {
                let base = block.base.as_deref().unwrap_or_default();
                [&block.ours, base, &block.theirs].into_iter().any(|lines| has(lines, b"<|=>"))
            }
        });
        Self { segments, ends_with_newline, is_ambiguous }
    }
}

/// Whether a line looks like the start or the end of a conflict, of any size: the user is asked before the file is
/// taken as resolved.
pub fn has_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        let first = line.bytes().next().unwrap_or_default();
        let size = line.bytes().take_while(|&byte| byte == first).count();
        matches!(first, b'<' | b'>') && size >= 7 && is_marker(line, first, size, true)
    })
}

/// `size` times `character`, then the end of the line (a trailing "\r" is allowed) or, for markers that carry a label,
/// a space.
pub(crate) fn is_marker(line: &str, character: u8, size: usize, allows_label: bool) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line).as_bytes();
    if line.len() < size || line[..size].iter().any(|&byte| byte != character) {
        return false;
    }
    match line.get(size) {
        None => true,
        Some(&next) => allows_label && next == b' ',
    }
}
