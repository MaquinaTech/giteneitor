use std::fs;

use giteneitor_core::Environment;

use super::Folder;
use crate::settings::{self, Cache, Layout, Settings, common_code_folders, matches_pattern};

/// The file of version 1, a macOS app written in Swift.
const FROM_SWIFT: &str = r#"{
    "rootFolders": ["/Users/x/Projects"], "favorites": ["/Users/x/Projects/a"], "hiddenRepos": [],
    "protectedBranches": ["main", "release/*"], "mergeSourceBranch": "develop",
    "fetchBeforeMerge": false, "autoFetchMinutes": 15, "editorAppPath": "/Applications/Zed.app",
    "commitHistory": ["fix: one"], "codeFontSize": 13, "showMenuBarExtra": true, "onlyInSwift": {"a": [1, 2]}
}"#;

#[test]
fn reads_and_keeps_the_preferences_of_the_swift_app() {
    let folder = Folder::new();
    let file = folder.join("settings.json");
    fs::write(&file, FROM_SWIFT).unwrap();
    let settings = Settings::load(&file);
    assert_eq!(settings.root_folders, ["/Users/x/Projects"]);
    assert_eq!((settings.auto_fetch_minutes, settings.code_font_size), (15, 13.0));
    assert_eq!((settings.merge_source_branch.as_str(), settings.fetch_before_merge), ("develop", false));
    assert_eq!(settings.editor_app_path.as_deref(), Some("/Applications/Zed.app"));
    assert!(settings.show_menu_bar_extra);

    // What this version does not know survives.
    settings::write(&file, &settings).unwrap();
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let mut expected = json(FROM_SWIFT);
    expected["codeFontSize"] = 13.0.into();
    for new in ["checkForUpdates", "showPullRequests"] {
        expected[new] = true.into();
    }
    assert_eq!(json(&fs::read_to_string(&file).unwrap()), expected);
}

#[test]
fn missing_preferences_get_their_default() {
    let folder = Folder::new();
    let file = folder.join("settings.json");
    fs::write(&file, r#"{"favorites": ["/a"]}"#).unwrap();
    let settings = Settings::load(&file);
    assert_eq!(settings.favorites, ["/a"]);
    assert_eq!(settings.protected_branches, ["main", "master"]);
}

#[test]
fn an_unreadable_file_is_kept_aside() {
    let folder = Folder::new();
    let file = folder.join("settings.json");
    fs::write(&file, "{ not json").unwrap();
    assert_eq!(Settings::load(&file), Settings::default());
    assert_eq!(fs::read_to_string(folder.join("settings.json.unreadable")).unwrap(), "{ not json");
    assert!(!file.exists());
}

#[test]
fn layout_and_cache_survive_damage() {
    let folder = Folder::new();
    // The folder is created when needed.
    let file = folder.join("new/window.json");
    let layout = Layout { width: Some(900.0), selected: Some("/a".into()), ..Default::default() };
    settings::write(&file, &layout).unwrap();
    assert_eq!(settings::read::<Layout>(&file), layout);
    fs::write(&file, "[").unwrap();
    assert_eq!(settings::read::<Layout>(&file), Layout::default());
    assert_eq!(settings::read::<Cache>(&folder.join("none.json")), Cache::default());
}

#[test]
fn the_cache_never_holds_secrets() {
    let mut environment = Environment::default();
    environment.set("PATH", "/bin");
    environment.set("GITHUB_TOKEN", "secret");
    let mut cache = Cache::default();
    cache.set_environment(&environment);
    assert!(!serde_json::to_string(&cache).unwrap().contains("secret"));
    assert_eq!(cache.environment().unwrap().get("PATH").unwrap(), "/bin");
    // Not even if the file was changed by hand.
    cache.environment.insert("GITHUB_TOKEN".into(), "secret".into());
    assert_eq!(cache.environment().unwrap().get("GITHUB_TOKEN"), None);
    assert!(Cache::default().environment().is_none());
}

#[test]
fn branch_patterns() {
    let matches = [
        ("main", "main", true),
        ("main", "main2", false),
        ("release/*", "release/1.0/fix", true),
        ("release/*", "releases", false),
        ("*-stable", "v1-stable-stable", true),
        ("v?.x", "v1.x", true),
        ("v?.x", "v10.x", false),
        ("*", "", true),
        ("a*b*c", "aXbXbc", true),
        ("a*b*c", "aXbX", false),
        ("", "main", false),
    ];
    for (pattern, branch, expected) in matches {
        assert_eq!(matches_pattern(pattern, branch), expected, "{pattern} {branch}");
    }
}

#[test]
fn recent_messages_without_repetitions() {
    let mut settings = Settings::default();
    for index in 0..40 {
        settings.remember_message(&format!("message {index}"));
    }
    settings.remember_message(" message 20\n");
    settings.remember_message("  ");
    assert_eq!(settings.commit_history.len(), 30);
    assert_eq!(settings.commit_history[..2], ["message 20", "message 39"]);
    assert_eq!(settings.commit_history.iter().filter(|message| *message == "message 20").count(), 1);
}

#[test]
fn usual_code_folders() {
    let home = Folder::new();
    for name in ["Projects", "Documents", "source/repos"] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    let text = |name: &str| home.join(name).to_string_lossy().into_owned();
    assert_eq!(common_code_folders(&home), [text("Projects"), text("source/repos")]);
}

#[test]
fn protected_branches_are_typed_separated_by_commas() {
    let mut settings = Settings::default();
    assert_eq!(settings.protected_text(), "main, master");
    settings.set_protected_text(" main ,, release/*, ");
    assert_eq!(settings.protected_branches, ["main", "release/*"]);
    assert!(settings.is_protected("release/2") && !settings.is_protected("master"));
    settings.set_protected_text("");
    assert!(settings.protected_branches.is_empty());
}

#[cfg(unix)]
#[test]
fn paths_in_the_home_folder_are_shown_short() {
    let home = std::env::home_dir().unwrap();
    assert_eq!(settings::shown_path(home.join("Projects/a").to_str().unwrap()), "~/Projects/a");
    assert_eq!(settings::shown_path(home.to_str().unwrap()), "~");
    assert_eq!(settings::shown_path("/opt/a"), "/opt/a");
}
