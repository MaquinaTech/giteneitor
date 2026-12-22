//! A server of the Model Context Protocol in the standard input and output (`giteneitor mcp`), which the agents start.
//! With it they read the review comments of their worktree and say what they did with each one.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Answer, Store, message};

/// Versions of the protocol that have what is used here. Another one is answered with the last.
const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

pub fn run() -> i32 {
    let store = Store::standard();
    let folder = std::env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from);
    let folder = folder.or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let mut output = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(answer) = answer(&store, &folder, &request)
            && writeln!(output, "{answer}").and_then(|_| output.flush()).is_err()
        {
            break;
        }
    }
    0
}

/// `None` for notifications, which are not answered.
pub fn answer(store: &Store, folder: &Path, request: &Value) -> Option<Value> {
    let id = request.get("id")?;
    let parameters = &request["params"];
    let result = match request["method"].as_str()? {
        "initialize" => {
            let wanted = parameters["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.into_iter().find(|version| *version == wanted).unwrap_or(VERSIONS[3]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "giteneitor", "version": env!("CARGO_PKG_VERSION") },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let result = call(store, folder, parameters["name"].as_str().unwrap_or_default(), &parameters["arguments"]);
            let (text, is_error) = match result {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        method => {
            let error = json!({ "code": -32601, "message": format!("Unknown method: {method}") });
            return Some(json!({ "jsonrpc": "2.0", "id": id, "error": error }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Value {
    let folder = json!({
        "type": "string",
        "description": "Absolute path of the worktree. By default, the folder where the session started.",
    });
    json!([
        {
            "name": "review_comments",
            "description": "The comments that the user left on the changes of this worktree in Giteneitor and that are \
                            not resolved.",
            "inputSchema": { "type": "object", "properties": { "folder": folder } },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "answer_comment",
            "description": "Tells the user what was done about one of their review comments. They see it in Giteneitor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The id of the comment." },
                    "answer": { "type": "string", "description": "What was done, or why not, in a sentence or two." },
                    "resolved": { "type": "boolean", "description": "The comment is addressed." },
                    "folder": folder,
                },
                "required": ["id", "answer", "resolved"],
            },
        },
    ])
}

fn call(store: &Store, folder: &Path, tool: &str, arguments: &Value) -> Result<String, String> {
    let folder = arguments["folder"].as_str().map_or(folder, Path::new);
    let worktree = store.worktree_of(folder);
    let sent = |worktree: &PathBuf| store.comments(worktree).into_iter().filter(|comment| comment.sent);
    match tool {
        "review_comments" => {
            let none = || "There are no review comments for this worktree.".to_owned();
            let Some(worktree) = worktree else { return Ok(none()) };
            let answers = store.answers(&worktree);
            let is_open = |id: &String| !answers.get(id).is_some_and(|answer| answer.resolved);
            let open: Vec<_> = sent(&worktree).filter(|comment| is_open(&comment.id)).collect();
            // Read here: they do not have to be given again.
            let delivered = |id: &String| Answer { id: id.clone(), delivered: true, ..Default::default() };
            let new: Vec<Answer> = store.pending(&worktree).iter().map(|comment| delivered(&comment.id)).collect();
            if !new.is_empty() {
                store.add_answers(&worktree, &new).map_err(|error| error.to_string())?;
            }
            Ok(if open.is_empty() { none() } else { message(&worktree, &open) })
        }
        "answer_comment" => {
            let id = arguments["id"].as_str().unwrap_or_default();
            let worktree = worktree.filter(|worktree| sent(worktree).any(|comment| comment.id == id));
            let worktree = worktree.ok_or_else(|| format!("There is no comment with id {id} in this worktree."))?;
            let answer = Answer {
                id: id.to_owned(),
                delivered: false,
                resolved: arguments["resolved"].as_bool().unwrap_or_default(),
                text: arguments["answer"].as_str().unwrap_or_default().chars().take(4_000).collect(),
            };
            store.add_answers(&worktree, &[answer]).map_err(|error| error.to_string())?;
            Ok("The user sees it now.".to_owned())
        }
        _ => Err(format!("Unknown tool: {tool}")),
    }
}
