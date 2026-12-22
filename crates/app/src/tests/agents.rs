use std::fs;
use std::path::Path;

use giteneitor_core::Environment;
use serde_json::{Value, json};

use super::Folder;
use crate::agents::connect::{self, Connection, changed};
use crate::agents::hook::handle;
use crate::agents::{Agent, Comment, State, Store, mcp};
use crate::ui::ConnectionProblem;
use crate::worktrees::{folder_for, worktree_name};

fn comment(id: &str, sent: bool) -> Comment {
    let (path, code, text) = ("a.rs".to_owned(), "let a = 1;".to_owned(), format!("text of {id}"));
    Comment { id: id.to_owned(), path, is_old: false, start: 3, end: 4, code, text, sent }
}

fn event(name: &str, cwd: &Path) -> Value {
    json!({ "hook_event_name": name, "session_id": "one", "cwd": cwd, "tool_name": "Edit" })
}

#[test]
fn hooks_say_what_an_agent_is_doing() {
    let root = Folder::new();
    let store = Store::new(root.join("store"));
    let state = |name: &str| {
        handle(&store, Agent::Claude, "cli", &event(name, &root));
        store.sessions().first().map(|session| (session.state, session.detail.clone()))
    };
    assert_eq!(state("UserPromptSubmit"), Some((State::Working, String::new())));
    assert_eq!(state("PermissionRequest"), Some((State::Waiting, "Edit".to_owned())));
    // The notification of the same thing keeps the name of the tool.
    let mut notification = event("Notification", &root);
    notification["notification_type"] = json!("permission_prompt");
    handle(&store, Agent::Claude, "cli", &notification);
    assert_eq!(store.sessions()[0].detail, "Edit");
    assert_eq!(state("PostToolUse"), Some((State::Working, String::new())));
    assert_eq!(state("Stop"), Some((State::Finished, String::new())));
    // One that says that it has been idle for a while is nothing new.
    notification["notification_type"] = json!("idle_prompt");
    handle(&store, Agent::Claude, "cli", &notification);
    assert_eq!(state("SomethingNew"), Some((State::Finished, String::new())));
    assert_eq!(state("SessionEnd"), None);

    // The name of a session does not choose where to write.
    let mut strange = event("Stop", &root);
    strange["session_id"] = json!("../../outside");
    handle(&store, Agent::Claude, "cli", &strange);
    assert!(root.join("store/sessions/claude-outside.json").exists());
    assert_eq!(handle(&store, Agent::Claude, "cli", &json!([1])), None);
}

#[test]
fn comments_are_given_once_and_only_to_their_worktree() {
    let root = Folder::new();
    let store = Store::new(root.join("store"));
    let (repo, inside) = (root.join("repo"), root.join("repo/.claude/worktrees/other"));
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(&inside).unwrap();
    fs::write(inside.join(".git"), "gitdir: x").unwrap();
    store.save_comments(&repo, vec![comment("c1", true), comment("c2", false)]).unwrap();

    assert_eq!(handle(&store, Agent::Claude, "cli", &event("Stop", &inside)), None);
    // A script in the same folder does not take them.
    assert_eq!(handle(&store, Agent::Claude, "sdk-cli", &event("Stop", &repo)), None);
    let answer = handle(&store, Agent::Claude, "cli", &event("Stop", &repo.join("src"))).unwrap();
    assert_eq!(answer["decision"], "block");
    let reason = answer["reason"].as_str().unwrap();
    assert!(reason.contains("a.rs:3-4") && reason.contains("text of c1") && !reason.contains("text of c2"), "{reason}");
    assert_eq!(store.session(Agent::Claude, "one").unwrap().state, State::Working);
    assert_eq!(handle(&store, Agent::Claude, "cli", &event("Stop", &repo)), None);

    // Before a message of the user.
    store.save_comments(&repo, vec![comment("c1", true), comment("c2", true)]).unwrap();
    let answer = handle(&store, Agent::Codex, "", &event("UserPromptSubmit", &repo)).unwrap();
    assert!(answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("text of c2"));

    // The server of the protocol.
    let call = |tool: &str, arguments: Value| {
        let request = json!({ "id": 7, "method": "tools/call", "params": { "name": tool, "arguments": arguments } });
        let answer = mcp::answer(&store, &repo, &request).unwrap();
        assert_eq!(answer["id"], 7);
        let result = &answer["result"];
        (result["content"][0]["text"].as_str().unwrap().to_owned(), result["isError"].as_bool().unwrap())
    };
    let (text, _) = call("review_comments", json!({}));
    assert!(text.contains("text of c1") && text.contains("text of c2"));
    assert!(!call("answer_comment", json!({ "id": "c1", "answer": "Done", "resolved": true })).1);
    assert!(call("answer_comment", json!({ "id": "c9", "answer": "Done", "resolved": true })).1);
    let (text, _) = call("review_comments", json!({}));
    assert!(!text.contains("text of c1") && text.contains("text of c2"));
    let answers = store.answers(&repo);
    assert!(answers["c1"].resolved && answers["c1"].delivered && answers["c1"].text == "Done");

    let start = json!({ "id": "a", "method": "initialize", "params": { "protocolVersion": "2025-06-18" } });
    assert_eq!(mcp::answer(&store, &repo, &start).unwrap()["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(mcp::answer(&store, &repo, &json!({ "method": "notifications/initialized" })), None);
    assert_eq!(mcp::answer(&store, &repo, &json!({ "id": 2, "method": "x" })).unwrap()["error"]["code"], -32601);

    // Without comments there are no files.
    store.save_comments(&repo, Vec::new()).unwrap();
    assert!(store.answers(&repo).is_empty() && store.worktree_of(&repo).is_none());
}

#[test]
fn connecting_keeps_what_the_user_has() {
    let mine = json!({ "hooks": [{ "type": "command", "command": "say done" }] });
    let settings = json!({
        "model": "opus",
        "hooks": { "Stop": [mine], "PreToolUse": [{ "matcher": "Bash", "hooks": [] }] },
        "zeta": [1, 2],
    });
    for agent in Agent::ALL {
        for program in ["/Applications/Giteneitor.app/x", "/home/it's me/giteneitor", "/a b/agent-hook c/g"] {
            let connected = changed(&settings, agent, Some(program)).unwrap();
            assert_eq!(connected["hooks"]["Stop"][0], mine);
            assert_eq!(connected["hooks"]["Stop"].as_array().unwrap().len(), 2);
            assert!(connected["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"].as_str().unwrap().contains("g"));
            // Again, or from another place: there is only one.
            assert_eq!(changed(&connected, agent, Some(program)).unwrap(), connected);
            let moved = changed(&connected, agent, Some("/other/g")).unwrap();
            assert_eq!(moved, changed(&settings, agent, Some("/other/g")).unwrap());
            // As it was, also the order.
            let back = changed(&moved, agent, None).unwrap();
            assert_eq!(back.to_string(), settings.to_string());
        }
        assert_eq!(changed(&changed(&json!({}), agent, Some("/g")).unwrap(), agent, None).unwrap(), json!({}));
        assert_eq!(changed(&json!([]), agent, Some("/g")), None);
        let strange = json!({ "hooks": { "Stop": [{ "matcher": "x" }, "text"] } });
        let back = changed(&changed(&strange, agent, Some("/g")).unwrap(), agent, None).unwrap();
        assert_eq!(back.to_string(), strange.to_string());
        assert_eq!(changed(&json!({ "hooks": [] }), agent, Some("/g")), None);
    }
}

#[test]
fn the_file_of_an_agent_is_changed_with_care() {
    let root = Folder::new();
    let folder = root.join("claude");
    // Without programs: `claude` is not run.
    let variables = [("CLAUDE_CONFIG_DIR", folder.to_str().unwrap()), ("CODEX_HOME", "/does/not/exist"), ("PATH", "")];
    let environment: Environment = variables.into_iter().collect();
    assert_eq!(connect::connection(Agent::Claude, &environment), Connection::Absent);
    assert_eq!(connect::connection(Agent::Codex, &environment), Connection::Absent);
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(connect::connection(Agent::Claude, &environment), Connection::Disconnected);

    let file = folder.join("settings.json");
    fs::write(&file, "{\n  \"model\": \"opus\"\n}\n").unwrap();
    let plan = connect::plan(Agent::Claude, true, &environment).unwrap();
    assert!(plan.added.contains("agent-hook") && !plan.added.contains("opus"));
    // It changed after the user saw the plan.
    fs::write(&file, "{\n  \"model\": \"sonnet\"\n}\n").unwrap();
    assert_eq!(plan.apply(&environment), Err(ConnectionProblem::Changed));
    let plan = connect::plan(Agent::Claude, true, &environment).unwrap();
    assert_eq!(plan.apply(&environment), Ok(false));
    assert_eq!(connect::connection(Agent::Claude, &environment), Connection::Connected);
    assert_eq!(fs::read_to_string(plan.copy()).unwrap(), "{\n  \"model\": \"sonnet\"\n}\n");

    let first = plan.copy();
    let plan = connect::plan(Agent::Claude, false, &environment).unwrap();
    plan.apply(&environment).unwrap();
    // The copy from before the first time stays.
    assert_ne!(plan.copy(), first);
    assert_eq!(fs::read_to_string(first).unwrap(), "{\n  \"model\": \"sonnet\"\n}\n");
    assert_eq!(connect::connection(Agent::Claude, &environment), Connection::Disconnected);
    assert_eq!(fs::read_to_string(&file).unwrap(), "{\n  \"model\": \"sonnet\"\n}\n");

    // With comments it is not JSON: it is not touched.
    fs::write(&file, "{ // mine\n}").unwrap();
    assert_eq!(connect::plan(Agent::Claude, true, &environment).err(), Some(ConnectionProblem::Unreadable));
}

#[test]
fn names_of_worktrees() {
    let root = Folder::new();
    let main = root.join("shop");
    assert_eq!(folder_for(&main, "fix/cart"), root.join("shop.worktrees/fix-cart"));
    fs::create_dir_all(root.join("shop.worktrees/fix-cart")).unwrap();
    assert_eq!(folder_for(&main, "fix/cart"), root.join("shop.worktrees/fix-cart-2"));
    let name = |path: &str| worktree_name(Path::new(path), Some(Path::new("/x/shop"))).unwrap();
    assert_eq!(name("/x/shop.worktrees/cart"), "cart");
    assert_eq!(name("/home/.codex/worktrees/1a2b/shop"), "1a2b");
}
