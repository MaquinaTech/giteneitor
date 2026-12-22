use crate::conflict::Conflict;
use crate::ui::{ConflictChoice, ConflictRowKind as Kind};

/// Ten common lines, a block with its base, two lines and a block that deletes.
fn text() -> String {
    let start: String = (1..=10).map(|line| format!("{line}\r\n")).collect();
    start
        + "<<<<<<< HEAD\r\n\tours\r\n||||||| base\r\nbase\r\n=======\r\ntheirs 1\r\ntheirs 2\r\n>>>>>>> other\r\n"
        + "a\r\nb\r\n<<<<<<< HEAD\r\n=======\r\nadded\r\n>>>>>>> other\r\n"
}

fn kinds(conflict: &Conflict) -> Vec<Kind> {
    conflict.rows().iter().map(|row| row.kind).collect()
}

#[test]
fn rows_pair_the_lines_of_both_versions() {
    use Kind::{Base, BaseLine, Block, Common, End, Fold, Lines, Sides};
    let conflict = Conflict::new(text(), false).unwrap();
    let start = [Common, Common, Common, Fold, Common, Common, Common];
    let first = [Block, Sides, Lines, Lines, End];
    let second = [Common, Common, Block, Sides, Lines, End];
    assert_eq!(kinds(&conflict), [&start[..], &first, &second].concat());

    let rows = conflict.rows();
    assert_eq!((rows[3].count, rows[6].left.as_str()), (4, "10"));
    assert_eq!((rows[8].left.as_str(), rows[8].right.as_str()), ("HEAD", "other"));
    // Without the line's end and with its tabs as spaces.
    assert_eq!((rows[9].left.as_str(), rows[9].right.as_str()), ("    ours", "theirs 1"));
    assert_eq!((rows[10].left_number.as_str(), rows[10].right_number.as_str()), ("", "2"));
    assert!(!rows[10].left_empty && rows[16].left_empty && !rows[16].right_empty);
    assert!(rows[7].has_base && !rows[14].has_base);

    conflict.unfold(0);
    conflict.toggle_base(1);
    let first = [Block, Sides, Lines, Lines, Base, BaseLine, End];
    assert_eq!(kinds(&conflict), [&[Common; 10][..], &first, &second].concat());
    conflict.toggle_base(1);
    assert!(!kinds(&conflict).contains(&Base));
}

#[test]
fn the_file_is_written_when_everything_is_chosen() {
    let conflict = Conflict::new(text(), false).unwrap();
    let version = conflict.version();
    conflict.choose(0, ConflictChoice::Both);
    assert!(conflict.version() != version && conflict.resolved().is_none());
    assert_eq!((conflict.chosen(), conflict.count()), (1, 2));
    assert_eq!(conflict.rows()[7].choice, ConflictChoice::Both);
    conflict.choose(1, ConflictChoice::Mine);
    let resolved = conflict.resolved().unwrap();
    assert!(resolved.ends_with("10\r\n\tours\r\ntheirs 1\r\ntheirs 2\r\na\r\nb\r\n"), "{resolved:?}");
    conflict.choose_all(ConflictChoice::None);
    assert!(conflict.resolved().is_none());
    // Blocks that do not exist are ignored.
    conflict.choose(9, ConflictChoice::Mine);
    assert_eq!(conflict.chosen(), 0);
}

#[test]
fn a_file_without_markers_has_nothing_to_choose() {
    assert!(Conflict::new("a\n=======\nb\n".into(), false).is_none());
    assert!(Conflict::new(String::new(), false).is_none());
}

/// Two titles underlined with seven `=`: which one separates the versions is a guess.
#[test]
fn versions_that_cannot_be_told_apart_are_not_offered() {
    let text = "<<<<<<< HEAD\nInstall\n=======\nours\n=======\ntheirs\n>>>>>>> other\n";
    assert!(Conflict::new(text.into(), false).is_none());
}

/// In a rebase git's "theirs" are the user's commits.
#[test]
fn mine_is_the_users_version_also_in_a_rebase() {
    let text = "<<<<<<< HEAD\nupstream\n=======\nmy work\n>>>>>>> 1234 (my commit)\n";
    let conflict = Conflict::new(text.into(), true).unwrap();
    let rows = conflict.rows();
    assert_eq!((rows[1].left.as_str(), rows[1].right.as_str()), ("1234 (my commit)", "HEAD"));
    assert_eq!((rows[2].left.as_str(), rows[2].right.as_str()), ("my work", "upstream"));
    conflict.choose(0, ConflictChoice::Mine);
    assert_eq!(conflict.rows()[0].choice, ConflictChoice::Mine);
    assert_eq!(conflict.resolved().unwrap(), "my work\n");
    conflict.choose_all(ConflictChoice::Incoming);
    assert_eq!(conflict.rows()[0].choice, ConflictChoice::Incoming);
    assert_eq!(conflict.resolved().unwrap(), "upstream\n");
}
