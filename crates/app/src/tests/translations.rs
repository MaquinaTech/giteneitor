//! Slint shows the English text when a translation is missing, without a word about it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// The text between quotes at the start of `rest`, and what follows it.
fn quoted(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.trim_start().strip_prefix('"')?;
    let mut escaped = false;
    let end = rest.find(|character| {
        let ends = character == '"' && !escaped;
        escaped = character == '\\' && !escaped;
        ends
    })?;
    Some((&rest[..end], &rest[end + 1..]))
}

/// Every `@tr("…")` of the interface, with its plural.
fn used() -> BTreeMap<String, Option<String>> {
    let mut texts = BTreeMap::new();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_some_and(|extension| extension == "slint") {
            for part in fs::read_to_string(&file).unwrap().split("@tr(").skip(1) {
                let (text, rest) = quoted(part).expect("@tr starts with a text");
                let plural = rest.trim_start().strip_prefix('|').and_then(quoted).map(|(plural, _)| plural.to_owned());
                texts.insert(text.to_owned(), plural);
            }
        }
    }
    texts
}

/// The entries of a `.po` file: the text, its plural and its translations.
fn translated(file: &str) -> BTreeMap<String, (Option<String>, Vec<String>)> {
    let mut entries = BTreeMap::new();
    for entry in file.split("\n\n").skip(1) {
        let value = |name: &str| entry.lines().find_map(|line| Some(quoted(line.strip_prefix(name)?)?.0.to_owned()));
        let translations = ["msgstr ", "msgstr[0] ", "msgstr[1] "].into_iter().filter_map(value).collect();
        let previous = entries.insert(value("msgid ").unwrap(), (value("msgid_plural "), translations));
        assert!(previous.is_none(), "twice: {entry}");
    }
    entries
}

#[test]
fn every_text_is_in_spanish() {
    let used = used();
    // On Windows git may have changed the line ends.
    let file = include_str!("../../lang/es/LC_MESSAGES/giteneitor.po").replace("\r\n", "\n");
    let translated = translated(&file);
    let names = |map: &mut dyn Iterator<Item = &String>| map.cloned().collect::<BTreeSet<_>>();
    assert_eq!(names(&mut used.keys()), names(&mut translated.keys()), "not the texts of the interface");
    let holes = |text: &str| (text.matches("{}").count(), text.contains("{n}"));
    for (text, plural) in &used {
        let (translated_plural, translations) = &translated[text];
        assert_eq!(plural, translated_plural, "{text}");
        assert_eq!(translations.len(), if plural.is_some() { 2 } else { 1 }, "{text}");
        for translation in translations {
            assert!(!translation.is_empty() && holes(text) == holes(translation), "{text}: {translation}");
        }
    }
}
