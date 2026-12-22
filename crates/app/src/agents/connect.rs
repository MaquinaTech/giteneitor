//! Adds this program to the configuration of an agent, and takes it out. Only when the user asks, who sees the change
//! before; a copy of the file is kept.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use giteneitor_core::{Environment, find_program, run_program};
use serde_json::{Map, Value, json};

use super::{Agent, hook};
use crate::ui::ConnectionProblem as Problem;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connection {
    /// The agent is not on this computer.
    #[default]
    Absent,
    Disconnected,
    Connected,
    /// Connected to a copy of the app that was somewhere else.
    Outdated,
}

/// A change in a configuration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub agent: Agent,
    pub connects: bool,
    pub file: PathBuf,
    /// The file when the plan was made. `None`: there was none.
    before: Option<String>,
    after: String,
    /// What is added, for the user to read it.
    pub added: String,
}

/// The events of each agent that say something about its state.
fn events(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Claude => &[
            "UserPromptSubmit",
            "PermissionRequest",
            "Notification",
            "PostToolUse",
            "PostToolUseFailure",
            "Stop",
            "StopFailure",
            "Interrupt",
            "SessionEnd",
        ],
        Agent::Codex => &["UserPromptSubmit", "PermissionRequest", "PostToolUse", "Stop", "Interrupt", "SessionEnd"],
    }
}

/// The agent waits for the answer of these two; for the others it does not.
fn is_answered(event: &str) -> bool {
    matches!(event, "UserPromptSubmit" | "Stop" | "SessionEnd")
}

fn folder(agent: Agent, environment: &Environment) -> PathBuf {
    let (variable, name) = match agent {
        Agent::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        Agent::Codex => ("CODEX_HOME", ".codex"),
    };
    let set = environment.get(variable).map(PathBuf::from).filter(|folder| folder.is_absolute());
    set.unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(name))
}

fn file(agent: Agent, environment: &Environment) -> PathBuf {
    folder(agent, environment).join(match agent {
        Agent::Claude => "settings.json",
        Agent::Codex => "hooks.json",
    })
}

/// This program, where it will still be tomorrow.
pub fn program() -> Result<PathBuf, Problem> {
    // An AppImage runs from a folder that only exists while it is open.
    let image = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|image| image.is_absolute());
    let program = image.or_else(|| std::env::current_exe().ok()).ok_or(Problem::Failed)?;
    let is_temporary = program.components().any(|part| part.as_os_str() == "AppTranslocation")
        || program.starts_with("/Volumes/Giteneitor");
    if is_temporary { Err(Problem::TemporaryPlace) } else { Ok(program) }
}

/// The start of the commands for a shell that does nothing if the app is not there any more. The program takes the place
/// of the shell, to notice when the agent ends.
const GUARD: &str = " ]; then exec ";

/// A command for the shell of an agent.
fn command(program: &str, arguments: &str) -> String {
    if cfg!(windows) {
        return format!("\"{program}\" {arguments}");
    }
    let program = format!("'{}'", program.replace('\'', r"'\''"));
    format!("if [ -x {program}{GUARD}{program} {arguments}; fi")
}

/// On Windows Claude may use one shell or another, so it runs the program without any.
fn claude_hook(program: &str, arguments: &[&str]) -> Value {
    if cfg!(windows) {
        json!({ "type": "command", "command": program, "args": arguments })
    } else {
        json!({ "type": "command", "command": command(program, &arguments.join(" ")) })
    }
}

fn hooks_for(agent: Agent, event: &str, program: &str) -> Vec<Value> {
    if agent == Agent::Codex {
        let command = command(program, "agent-hook codex");
        let mut hook = json!({ "type": "command", "command": command, "timeout": 10 });
        if !is_answered(event) {
            hook["async"] = json!(true);
        }
        return vec![hook];
    }
    let mut hook = claude_hook(program, &["agent-hook", "claude"]);
    hook["timeout"] = json!(10);
    if !is_answered(event) {
        hook["async"] = json!(true);
    }
    let mut hooks = vec![hook];
    if event == "Stop" {
        // Stays until the user sends comments, and then the agent goes on with them.
        let mut waiting = claude_hook(program, &["agent-hook", "claude", "wait"]);
        waiting["asyncRewake"] = json!(true);
        waiting["timeout"] = json!(hook::WAIT.as_secs());
        hooks.push(waiting);
    }
    hooks
}

/// The program of a hook that this app added.
fn own_program(hook: &Value) -> Option<String> {
    let command = hook["command"].as_str()?;
    if hook["args"].get(0).and_then(Value::as_str) == Some("agent-hook") {
        return Some(command.to_owned());
    }
    let (program, _) = command.rsplit_once(" agent-hook ")?;
    let program = program.split_once(GUARD).map_or(program, |(_, program)| program);
    Some(match program.strip_prefix('"').and_then(|program| program.strip_suffix('"')) {
        Some(program) => program.to_owned(),
        None => program.strip_prefix('\'')?.strip_suffix('\'')?.replace(r"'\''", "'"),
    })
}

fn own_programs(settings: &Value) -> Vec<String> {
    let groups = settings["hooks"].as_object().into_iter().flat_map(Map::values).filter_map(Value::as_array).flatten();
    groups.filter_map(|group| group["hooks"].as_array()).flatten().filter_map(own_program).collect()
}

/// `settings` with the hooks of this app if there is a `program`, and without them otherwise. `None` if they do not have
/// the shape that they should.
pub fn changed(settings: &Value, agent: Agent, program: Option<&str>) -> Option<Value> {
    let mut settings = settings.clone();
    let root = settings.as_object_mut()?;
    let had_hooks = root.contains_key("hooks");
    let hooks = root.entry("hooks").or_insert_with(|| json!({})).as_object_mut()?;
    for groups in hooks.values_mut() {
        let groups = groups.as_array_mut()?;
        for group in groups.iter_mut() {
            if let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let count = hooks.len();
                hooks.retain(|hook| own_program(hook).is_none());
                // To tell it from one that the user left empty.
                if hooks.is_empty() && count > 0 {
                    *group = Value::Null;
                }
            }
        }
        groups.retain(|group| !group.is_null());
    }
    if let Some(program) = program {
        for event in events(agent) {
            let groups = hooks.entry(*event).or_insert_with(|| json!([])).as_array_mut()?;
            groups.push(json!({ "hooks": hooks_for(agent, event, program) }));
        }
    }
    hooks.retain(|event, groups| {
        !events(agent).contains(&event.as_str()) || groups.as_array().is_none_or(|groups| !groups.is_empty())
    });
    if hooks.is_empty() && (program.is_none() || !had_hooks) {
        root.shift_remove("hooks");
    }
    Some(settings)
}

pub fn connection(agent: Agent, environment: &Environment) -> Connection {
    if !folder(agent, environment).is_dir() {
        return Connection::Absent;
    }
    let settings = fs::read(file(agent, environment)).ok();
    let settings: Value = settings.and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    let programs = own_programs(&settings);
    let current = program().ok().map(|program| program.to_string_lossy().into_owned());
    match programs.first() {
        None => Connection::Disconnected,
        Some(program) if programs.iter().all(|other| other == program) && Some(program) == current.as_ref() => {
            Connection::Connected
        }
        Some(_) => Connection::Outdated,
    }
}

pub fn plan(agent: Agent, connects: bool, environment: &Environment) -> Result<Plan, Problem> {
    let program = if connects { Some(program()?.to_string_lossy().into_owned()) } else { None };
    let file = file(agent, environment);
    let before = match fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(Problem::Unreadable),
    };
    let text = before.as_deref().map(str::trim).filter(|text| !text.is_empty()).unwrap_or("{}");
    let settings: Value = serde_json::from_str(text).map_err(|_| Problem::Unreadable)?;
    let after = changed(&settings, agent, program.as_deref()).ok_or(Problem::Unreadable)?;
    let pretty = |value: &Value| serde_json::to_string_pretty(value).map_err(|_| Problem::Failed);
    let added = match changed(&json!({}), agent, program.as_deref()) {
        Some(added) if connects => pretty(&added)?,
        _ => String::new(),
    };
    Ok(Plan { agent, connects, file, before, after: pretty(&after)? + "\n", added })
}

/// The server is for all the projects of the user.
fn scope(agent: Agent) -> &'static [&'static str] {
    if agent == Agent::Claude { &["--scope", "user"] } else { &[] }
}

/// For the user to register the server of `mcp`, or remove it, in a terminal.
pub fn server_command(agent: Agent, connects: bool) -> String {
    let (id, scope) = (agent.id(), scope(agent).join(" "));
    let program = program().unwrap_or_default();
    let command = if connects {
        format!("{id} mcp add {scope} giteneitor -- \"{}\" mcp", program.display())
    } else {
        format!("{id} mcp remove {scope} giteneitor")
    };
    command.replace("  ", " ")
}

impl Plan {
    /// Where the previous version of the file is kept. The one from before the first time is not replaced later.
    pub fn copy(&self) -> PathBuf {
        let settings = self.before.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        let is_first = own_programs(&settings).is_empty();
        self.file.with_extension(if is_first { "json.before-giteneitor" } else { "json.with-giteneitor" })
    }

    /// Writes it, unless the file changed since the user saw the plan, and tells the agent about the server of
    /// `mcp`. The second is `false` if that could not be done: the rest works without it.
    pub fn apply(&self, environment: &Environment) -> Result<bool, Problem> {
        if fs::read_to_string(&self.file).ok() != self.before {
            return Err(Problem::Changed);
        }
        self.write().map_err(|_| Problem::Failed)?;
        Ok(self.set_server(environment))
    }

    fn write(&self) -> io::Result<()> {
        // It may be a link to a file that the user keeps somewhere else.
        let file = fs::canonicalize(&self.file).unwrap_or_else(|_| self.file.clone());
        let temporary = file.with_extension("json.giteneitor-new");
        if self.before.is_some() {
            fs::copy(&file, self.copy())?;
            // With its permissions.
            fs::copy(&file, &temporary)?;
        }
        fs::write(&temporary, &self.after)?;
        fs::rename(&temporary, &file)
    }

    fn set_server(&self, environment: &Environment) -> bool {
        let Some(command) = find_program(self.agent.id(), environment) else { return false };
        let run = |arguments: &[&str]| run_program(&command, arguments, environment, Duration::from_secs(20)).is_ok();
        let scope = scope(self.agent);
        // The one of another place, if there is any.
        let is_removed =
            run(&[&["mcp", "remove"], scope, &["giteneitor"]].concat()) || !run(&["mcp", "get", "giteneitor"]);
        let Some(program) = program().ok().filter(|_| self.connects) else { return is_removed };
        run(&[&["mcp", "add"], scope, &["giteneitor", "--", &program.to_string_lossy(), "mcp"]].concat())
    }
}
