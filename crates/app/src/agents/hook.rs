//! What runs when an agent says that something happened: `giteneitor agent-hook claude`, with the event in the
//! standard input. It ends at once, prints nothing unless there are comments for the agent, and never fails: a problem
//! here must not disturb the agent.

use std::io::Read;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Agent, Session, State, Store, now};

/// The event of a finished turn keeps a process waiting this long for comments. The hook has the same limit.
pub const WAIT: Duration = Duration::from_secs(8 * 60 * 60);

/// Bigger events are not read whole. They only have more text.
const MAX_EVENT_BYTES: u64 = 32_000_000;

/// How often a waiting process looks for comments.
const INTERVAL: Duration = Duration::from_secs(1);

/// Runs `giteneitor agent-hook <agent> [wait]` and returns the exit code.
pub fn run(arguments: &[String]) -> i32 {
    let Some(agent) = arguments.first().and_then(|agent| Agent::from_id(agent)) else { return 0 };
    let mut event = Vec::new();
    std::io::stdin().take(MAX_EVENT_BYTES).read_to_end(&mut event).ok();
    let Ok(event) = serde_json::from_slice::<Value>(&event) else { return 0 };
    let (store, entrypoint) = (Store::standard(), std::env::var("CLAUDE_CODE_ENTRYPOINT").unwrap_or_default());
    if arguments.get(1).is_some_and(|argument| argument == "wait") {
        if !can_wait(agent, &entrypoint) {
            return 0;
        }
        return match wait(&store, agent, &event) {
            Some(message) => {
                eprintln!("{message}");
                2
            }
            None => 0,
        };
    }
    if let Some(answer) = handle(&store, agent, &entrypoint, &event) {
        println!("{answer}");
    }
    0
}

/// `claude -p`, and the programs that use it, do not end until their hooks do: only a session in a terminal can have one
/// that waits.
fn can_wait(agent: Agent, entrypoint: &str) -> bool {
    agent == Agent::Claude && entrypoint == "cli"
}

/// Notes what the event says, and returns what to answer to the agent, if anything. `entrypoint`: how Claude Code was
/// started, as it says in `CLAUDE_CODE_ENTRYPOINT`.
pub fn handle(store: &Store, agent: Agent, entrypoint: &str, event: &Value) -> Option<Value> {
    let text = |name: &str| event[name].as_str().unwrap_or_default();
    let (name, id, cwd) = (text("hook_event_name"), text("session_id"), Path::new(text("cwd")));
    if id.is_empty() || !cwd.is_absolute() {
        return None;
    }
    let save = |state, detail: &str| {
        let (session, cwd, detail) = (id.to_owned(), cwd.to_owned(), detail.to_owned());
        store
            .save_session(&Session {
                agent,
                session,
                cwd,
                state,
                detail,
                at: now(),
                waits: can_wait(agent, entrypoint),
            })
            .ok();
    };
    // `claude -p` in a script is not the session that the user is reviewing.
    let take = || if entrypoint == "sdk-cli" { None } else { store.take_pending(cwd) };
    match name {
        "UserPromptSubmit" => {
            save(State::Working, "");
            let message = take()?;
            Some(json!({ "hookSpecificOutput": { "hookEventName": name, "additionalContext": message } }))
        }
        "Stop" => match take() {
            // The agent goes on with the comments.
            Some(message) => {
                save(State::Working, "");
                Some(json!({ "decision": "block", "reason": message }))
            }
            None => {
                save(State::Finished, "");
                None
            }
        },
        "StopFailure" | "Interrupt" => {
            save(State::Finished, "");
            None
        }
        "PermissionRequest" => {
            save(State::Waiting, text("tool_name"));
            None
        }
        "Notification" => {
            let asks = ["permission_prompt", "elicitation_dialog", "elicitation_url_dialog", "agent_needs_input"];
            // It may come after the event that has the name of the tool.
            let is_known = store.session(agent, id).is_some_and(|session| session.state == State::Waiting);
            if asks.contains(&text("notification_type")) && !is_known {
                save(State::Waiting, "");
            }
            None
        }
        // It happens all the time: it is only written when it says something new.
        "PostToolUse" | "PostToolUseFailure" => {
            let known = store.session(agent, id);
            let is_news = known.is_none_or(|known| known.state != State::Working || now() - known.at > 60_000);
            if is_news {
                save(State::Working, "");
            }
            None
        }
        "SessionEnd" => {
            store.delete_session(agent, id);
            None
        }
        _ => None,
    }
}

/// Waits, after a turn, for the user to send comments, and returns them. `None` as soon as there is another turn or the
/// session ends.
fn wait(store: &Store, agent: Agent, event: &Value) -> Option<String> {
    let id = event["session_id"].as_str()?;
    let cwd = Path::new(event["cwd"].as_str()?);
    #[cfg(unix)]
    let parent = std::os::unix::process::parent_id();
    let start = Instant::now();
    // The hook that notes the end of the turn runs at the same time.
    sleep(INTERVAL * 2);
    let turn = store.session(agent, id).filter(|session| session.state == State::Finished)?.at;
    while start.elapsed() < WAIT {
        #[cfg(unix)]
        if std::os::unix::process::parent_id() != parent {
            return None;
        }
        store.session(agent, id).filter(|session| session.state == State::Finished && session.at == turn)?;
        if let Some(message) = store.take_pending(cwd) {
            let (session, cwd) = (id.to_owned(), cwd.to_owned());
            let (state, detail) = (State::Working, String::new());
            let session = Session { agent, session, cwd, state, detail, at: now(), waits: true };
            store.save_session(&session).ok();
            return Some(message);
        }
        sleep(INTERVAL);
    }
    None
}
