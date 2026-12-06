//! `hotend chats`: the chats of a project. A chat is a conversation with its own line of
//! versions, started from a version of the project. Commands that take a chat act in the
//! project's active chat unless `--chat` names another; `hotend chats use` changes the
//! active chat.
//!
//! Each subcommand is one call into the core (`project_get`, `chat_create`, `chat_use`,
//! `chat_rename`, `chat_archive`).

use std::path::PathBuf;

use clap::Subcommand;
use hotend_core::{Chat, SecretBackend};

use crate::error::CliError;
use crate::{ProjectArg, app, render, table};

#[derive(Debug, Subcommand)]
pub enum ChatsCommand {
    /// List the project's chats: the version each started from and its current version.
    /// The active chat is marked with *. Archived chats are left out unless --all.
    List {
        #[command(flatten)]
        project: ProjectArg,
        /// List archived chats too.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Start a chat from a version and make it the active chat. Refused while a message is
    /// in progress in the project.
    New {
        /// The version to start from (default: the active chat's current version).
        #[arg(long, value_name = "VERSION")]
        from: Option<u32>,
        /// The chat's name, one plain line (default: Hotend names it).
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        project: ProjectArg,
        #[arg(long)]
        json: bool,
    },
    /// Make a chat the active one: commands without --chat then act in it.
    Use {
        /// Chat id, the start of an id, or a name.
        chat: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Rename a chat; Hotend no longer names it.
    Rename {
        /// Chat id, the start of an id, or a name.
        chat: String,
        /// The new name, one plain line.
        name: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// Archive a chat: it is hidden and read only. With --bring-back, bring it back.
    Archive {
        /// Chat id, the start of an id, or a name.
        chat: String,
        /// Bring an archived chat back instead.
        #[arg(long)]
        bring_back: bool,
        #[command(flatten)]
        project: ProjectArg,
    },
}

fn print_json(value: &impl serde::Serialize) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| CliError::failed(e.to_string()))?;
    println!("{text}");
    Ok(())
}

fn version_text(version: Option<u32>) -> String {
    version.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// One row per chat, the active one marked with `*`.
fn chats_table(chats: &[&Chat], active: &str) -> String {
    let rows: Vec<Vec<String>> = chats
        .iter()
        .map(|chat| {
            let mark = if chat.id == active { " *" } else { "" };
            vec![
                format!("{}{mark}", render::shorten(&render::clean(&chat.name), 40)),
                chat.id.clone(),
                version_text(chat.start_version),
                version_text(chat.current_version),
                if chat.archived { "archived" } else { "" }.to_owned(),
            ]
        })
        .collect();
    table::render(&["chat", "id", "from", "current", ""], &rows)
}

pub async fn run(command: ChatsCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = app::open_core(data_dir, SecretBackend::from_env()).await?;
    match command {
        ChatsCommand::List { project, all, json } => {
            let project = app::find_project(&core, project.project.as_deref()).await?;
            let detail = core.project_get(&project.id, None).await?;
            let listed: Vec<&Chat> = detail
                .chats
                .iter()
                .filter(|chat| all || !chat.archived)
                .collect();
            if json {
                return print_json(&listed);
            }
            println!("project {}  {}", project.id, render::clean(&project.name));
            println!("chats (* = active):");
            print!("{}", chats_table(&listed, &detail.project.active_chat));
            let hidden = detail.chats.len() - listed.len();
            if hidden > 0 {
                println!("{hidden} archived; `hotend chats list --all` lists them");
            }
        }
        ChatsCommand::New {
            from,
            name,
            project,
            json,
        } => {
            let project = app::find_project(&core, project.project.as_deref()).await?;
            let from = match from.or(project.current_version) {
                Some(version) => version,
                None => {
                    return Err(CliError::setup(
                        "the project has no version yet; build one first",
                    ));
                }
            };
            let chat = core.chat_create(&project.id, from, name.as_deref()).await?;
            if json {
                return print_json(&chat);
            }
            println!(
                "chat \"{}\" ({}) starts from version {from} and is the active chat of {}",
                render::clean(&chat.name),
                chat.id,
                render::clean(&project.name)
            );
        }
        ChatsCommand::Use { chat, project } => {
            let project = app::find_project(&core, project.project.as_deref()).await?;
            let found = app::find_chat(&core, &project.id, &chat).await?;
            let chat = core.chat_use(&project.id, &found.id).await?;
            println!(
                "chat \"{}\" is the active chat of {}; its current version is {}",
                render::clean(&chat.name),
                render::clean(&project.name),
                version_text(chat.current_version)
            );
        }
        ChatsCommand::Rename {
            chat,
            name,
            project,
        } => {
            let project = app::find_project(&core, project.project.as_deref()).await?;
            let found = app::find_chat(&core, &project.id, &chat).await?;
            let chat = core.chat_rename(&project.id, &found.id, &name).await?;
            println!(
                "chat {} is named \"{}\"",
                chat.id,
                render::clean(&chat.name)
            );
        }
        ChatsCommand::Archive {
            chat,
            bring_back,
            project,
        } => {
            let project = app::find_project(&core, project.project.as_deref()).await?;
            let found = app::find_chat(&core, &project.id, &chat).await?;
            let chat = core
                .chat_archive(&project.id, &found.id, !bring_back)
                .await?;
            if bring_back {
                println!("chat \"{}\" is back", render::clean(&chat.name));
            } else {
                println!(
                    "chat \"{}\" is archived: hidden and read only; `hotend chats archive \
                     --bring-back` brings it back",
                    render::clean(&chat.name)
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, name: &str, start: Option<u32>, archived: bool) -> Chat {
        Chat {
            id: id.into(),
            project_id: "p".into(),
            name: name.into(),
            start_version: start,
            current_version: Some(start.unwrap_or(1) + 1),
            archived,
            auto_name: false,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn the_table_marks_the_active_chat_and_cleans_names() {
        let main = chat("p", "Main", None, false);
        let side = chat("c2", "Taller\u{1b}[31m box", Some(2), true);
        let text = chats_table(&[&main, &side], "p");
        assert!(text.contains("Main *"), "{text}");
        assert!(!text.contains('\u{1b}'), "{text}");
        assert!(text.contains("archived"), "{text}");
        let side_row = text
            .lines()
            .find(|line| line.contains("c2"))
            .unwrap_or_default();
        assert!(
            side_row.contains(" 2 ") && side_row.contains(" 3 "),
            "{text}"
        );
    }
}
