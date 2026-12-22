#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`
    NoNewline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffHunk {
    /// The whole `@@ -a,b +c,d @@ context` line.
    pub header: String,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
}

impl DiffHunk {
    /// A block without its lines, from its `@@` line.
    pub fn from_header(header: &str) -> Option<Self> {
        parse_hunk_header(header)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub is_binary: bool,
    pub hunks: Vec<DiffHunk>,
    /// File modes (`100644`, `100755`, `120000`…) when they change, or of a new or deleted file.
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    /// The diff exceeded the size limit and was not loaded.
    pub is_too_large: bool,
}

impl FileDiff {
    pub fn path(&self) -> Option<&str> {
        self.new_path.as_deref().or(self.old_path.as_deref())
    }

    /// Only the mode changed (e.g. `chmod +x`).
    pub fn is_mode_change_only(&self) -> bool {
        self.hunks.is_empty()
            && !self.is_binary
            && self.old_mode.is_some()
            && self.new_mode.is_some()
            && self.old_mode != self.new_mode
    }

    pub fn additions(&self) -> usize {
        self.count(LineKind::Added)
    }

    pub fn deletions(&self) -> usize {
        self.count(LineKind::Removed)
    }

    fn count(&self, kind: LineKind) -> usize {
        self.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.kind == kind).count()
    }
}

/// A hunk being read: hunks are read by their line counts, so blank context lines written as empty lines
/// (`diff.suppressBlankEmpty`) keep their numbers and lines that look like headers are content.
struct OpenHunk {
    hunk: DiffHunk,
    old_line: u32,
    new_line: u32,
    old_left: u32,
    new_left: u32,
}

impl OpenHunk {
    fn new(hunk: DiffHunk) -> Self {
        Self {
            old_line: hunk.old_start,
            new_line: hunk.new_start,
            old_left: hunk.old_count,
            new_left: hunk.new_count,
            hunk,
        }
    }

    /// Adds a line; `false` if it does not belong to the hunk.
    fn push(&mut self, line: &[u8]) -> bool {
        let first = line.first().copied();
        let has_old = self.old_left > 0;
        let has_new = self.new_left > 0;
        let kind = match first {
            Some(b'+') if has_new => LineKind::Added,
            Some(b'-') if has_old => LineKind::Removed,
            Some(b' ') | None if has_old && has_new => LineKind::Context,
            Some(b'\\') => LineKind::NoNewline,
            _ => return false,
        };
        // The note is kept whole, as git prints it.
        let text = if kind == LineKind::NoNewline { line } else { line.get(1..).unwrap_or_default() };
        let in_old = matches!(kind, LineKind::Context | LineKind::Removed);
        let in_new = matches!(kind, LineKind::Context | LineKind::Added);
        self.hunk.lines.push(DiffLine {
            kind,
            text: String::from_utf8_lossy(text).into_owned(),
            old_number: in_old.then_some(self.old_line),
            new_number: in_new.then_some(self.new_line),
        });
        self.old_line += u32::from(in_old);
        self.old_left -= u32::from(in_old);
        self.new_line += u32::from(in_new);
        self.new_left -= u32::from(in_new);
        true
    }
}

/// Parses unified diffs from `git diff` (with `a/` and `b/` prefixes). Combined diffs (`diff --cc`, conflicted files)
/// are skipped.
pub fn parse_diff(data: &[u8]) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current: Option<FileDiff> = None;
    let mut open: Option<OpenHunk> = None;

    let data = data.strip_suffix(b"\n").unwrap_or(data);
    for line in data.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(hunk) = &mut open {
            if hunk.push(line) {
                continue;
            }
            close(&mut open, &mut current);
        }

        let line = &*String::from_utf8_lossy(line);
        if let Some(header) = line.strip_prefix("diff --git ") {
            files.extend(current.take());
            let (old_path, new_path) = header_paths(header);
            current = Some(FileDiff { old_path, new_path, ..Default::default() });
            continue;
        }
        if line.starts_with("diff --cc ") || line.starts_with("diff --combined ") {
            files.extend(current.take());
            continue;
        }
        let Some(file) = &mut current else { continue };
        let after = |prefixes: [&str; 2]| prefixes.iter().find_map(|prefix| line.strip_prefix(prefix));

        if line.starts_with("@@ ") {
            open = parse_hunk_header(line).map(OpenHunk::new);
        } else if let Some(path) = line.strip_prefix("--- ") {
            file.old_path = parse_path(path, "a/");
        } else if let Some(path) = line.strip_prefix("+++ ") {
            file.new_path = parse_path(path, "b/");
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            file.is_binary = true;
        } else if let Some(path) = after(["rename from ", "copy from "]) {
            file.old_path = Some(unquoted(path));
        } else if let Some(path) = after(["rename to ", "copy to "]) {
            file.new_path = Some(unquoted(path));
        } else if let Some(mode) = line.strip_prefix("old mode ") {
            file.old_mode = Some(mode.to_owned());
        } else if let Some(mode) = line.strip_prefix("new mode ") {
            file.new_mode = Some(mode.to_owned());
        } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
            file.old_mode = Some(mode.to_owned());
            file.new_path = None;
        } else if let Some(mode) = line.strip_prefix("new file mode ") {
            file.new_mode = Some(mode.to_owned());
            file.old_path = None;
        }
    }
    close(&mut open, &mut current);
    files.extend(current);
    files
}

fn close(open: &mut Option<OpenHunk>, file: &mut Option<FileDiff>) {
    if let (Some(open), Some(file)) = (open.take(), file) {
        file.hunks.push(open.hunk);
    }
}

/// `@@ -12,6 +12,9 @@ context`
fn parse_hunk_header(line: &str) -> Option<DiffHunk> {
    let range = |text: &str| -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let mut parts = line.split(' ').skip(1);
    let (old_start, old_count) = range(parts.next()?.strip_prefix('-')?)?;
    let (new_start, new_count) = range(parts.next()?.strip_prefix('+')?)?;
    Some(DiffHunk { header: line.to_owned(), old_start, old_count, new_start, new_count, lines: Vec::new() })
}

/// Path of a `---`/`+++` line. git appends a tab after unquoted names that contain spaces.
fn parse_path(text: &str, prefix: &str) -> Option<String> {
    let value = if text.starts_with('"') { unquoted(text) } else { text.split('\t').next().unwrap_or(text).to_owned() };
    if value == "/dev/null" {
        return None;
    }
    Some(without_prefix(&value, prefix))
}

fn without_prefix(value: &str, prefix: &str) -> String {
    value.strip_prefix(prefix).unwrap_or(value).to_owned()
}

/// Paths of a `diff --git a/x b/y` header, used when there are no `---`/`+++` lines (binary files, mode changes, pure
/// renames).
pub(crate) fn header_paths(text: &str) -> (Option<String>, Option<String>) {
    let (old, new) = if text.starts_with('"') {
        let (old, end) = unquote(text);
        (old, text[end..].trim_start_matches(' '))
    } else if let Some(split) = text.ends_with('"').then(|| text.rfind(" \"")).flatten() {
        (text[..split].to_owned(), &text[split + 1..])
    } else {
        // Unquoted names may contain spaces: when both sides are equal the header is symmetric.
        let half = text.len() / 2;
        if let (Some(first), Some(second)) = (text.get(..half), text.get(half + 1..))
            && first.get(2..).is_some()
            && first.get(2..) == second.get(2..)
        {
            return (Some(without_prefix(first, "a/")), Some(without_prefix(second, "b/")));
        }
        let Some(split) = text.find(" b/") else { return (None, None) };
        (text[..split].to_owned(), &text[split + 1..])
    };
    (Some(without_prefix(&old, "a/")), Some(without_prefix(&unquoted(new), "b/")))
}

pub(crate) fn unquoted(text: &str) -> String {
    if text.starts_with('"') { unquote(text).0 } else { text.to_owned() }
}

/// Decodes a C-style quoted name (`"dir/\303\255ndice \"q\".txt"`), as git writes paths with special characters.
/// Returns the value and the index after the closing quote.
fn unquote(text: &str) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut value = Vec::with_capacity(bytes.len());
    let mut index = 1;
    while let Some(&byte) = bytes.get(index) {
        index += 1;
        if byte == b'"' {
            return (String::from_utf8_lossy(&value).into_owned(), index);
        }
        let Some(&escape) = bytes.get(index).filter(|_| byte == b'\\') else {
            value.push(byte);
            continue;
        };
        index += 1;
        value.push(match escape {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            b'0'..=b'7' => {
                let mut code = u32::from(escape - b'0');
                for _ in 0..2 {
                    let Some(&digit @ b'0'..=b'7') = bytes.get(index) else { break };
                    code = code * 8 + u32::from(digit - b'0');
                    index += 1;
                }
                code as u8
            }
            other => other,
        });
    }
    (String::from_utf8_lossy(&value).into_owned(), text.len())
}
