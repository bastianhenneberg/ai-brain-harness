//! Control `DevStacks` without a browser.
//!
//! A local dev stack used to start only from the button under
//! `/command-center/development`, so only with a logged-in browser. Several
//! agent sessions share ONE window on the user's machine, the active tab
//! jumps there, and a session that wanted to prove its work in the UI could
//! not reach its stack.
//!
//! **The answer is passed through, not rebuilt.** Address, port, services
//! and the `docker ps` check are written by `devstack-tool` on the instance;
//! here they are only printed. A second place that describes the same answer
//! is a second place that can drift from it (same pattern as `aufgaben`).
//!
//! The stack always runs on the INSTANCE's machine, not on this one. That is
//! the point, not a flaw: Docker, address and reverse proxy live there, and
//! that is why control goes through the instance.

use crate::config;
use crate::mcp;

const HELP: &str = "\
ai-brain-harness devstack <command> [project]

  status <project>   Is the stack running? With address, port and a docker ps check
  start <project>    Start the stack (and check that THIS one came up)
  stop <project>     Stop the stack; the stack's database stays
  list               What can be started and what is running now

The project is the codebase slug, e.g. example-project.

Look at the uptime before stopping: several sessions work on the instance's
machine at the same time. A stack that has been running for half an hour
very likely belongs to someone else.

Log in to the stack afterwards without a password (on the instance's machine):
  docker exec -e HOME=/tmp devstack-<project>-php-1 php artisan dev:login-link
";

/// `devstack status|start|stop|list [project]`
pub fn verwalten(args: &[String]) -> Result<(), String> {
    let command = match args.first().map(String::as_str) {
        Some("--help" | "-h" | "help") | None => {
            print!("{HELP}");

            return Ok(());
        }
        Some(w) => w,
    };

    let action = match command {
        "status" | "start" | "stop" => command,
        "liste" | "list" => "liste",
        other => return Err(format!("Unknown: devstack {other}\n\n{HELP}")),
    };

    // The project is the next word. It is never an option, so `--` words are
    // not taken as a project; otherwise a typo would answer "no codebase
    // --jso found".
    let project = args
        .get(1)
        .filter(|w| !w.starts_with("--"))
        .map(String::as_str);

    if action != "liste" && project.is_none() {
        return Err(format!(
            "`devstack {action}` needs a project, e.g. `devstack {action} example-project`.\n\n{HELP}"
        ));
    }

    let mut payload = serde_json::json!({ "aktion": action });

    if let Some(p) = project {
        payload["projekt"] = serde_json::json!(p);
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let text = mcp::call_tool_text(&connection, &token, "devstack-tool", payload)?;

    println!("{}", text.trim_end());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verwalten;

    fn w(parts: &[&str]) -> Vec<String> {
        parts.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn no_command_prints_help_not_an_error() {
        // A bare call must not end as a failure: it is the question "what
        // can this do?".
        assert!(verwalten(&[]).is_ok());
    }

    #[test]
    fn unknown_command_shows_help() {
        let err = verwalten(&w(&["neustarten"])).unwrap_err();

        assert!(err.contains("Unknown: devstack neustarten"), "{err}");
        assert!(err.contains("list"), "the help belongs with it: {err}");
    }

    #[test]
    fn start_without_project_asks_instead_of_starting() {
        // More important than the message: NO call goes out here. `start`
        // without a project must not guess.
        let err = verwalten(&w(&["start"])).unwrap_err();

        assert!(err.contains("needs a project"), "{err}");
        assert!(err.contains("example-project"), "{err}");
    }

    #[test]
    fn an_option_is_not_taken_as_project() {
        // Otherwise it would say "no codebase --jso found", an answer to the
        // wrong question.
        let err = verwalten(&w(&["status", "--json"])).unwrap_err();

        assert!(err.contains("needs a project"), "{err}");
    }
}
