//! Wiring shared by the commands: opening the core, choosing the secret store, installing
//! the slicer backend and finding the project a command names.
//!
//! Guarantee: a slice requested here runs through `hotend-slicer` (sandboxed, version
//! policy applied). The stand-in slicer is used only when the caller asks for it, and its
//! results carry the `fake_slicer` warning.

use std::path::PathBuf;

use hotend_core::modeling::VerdictOptions;
use hotend_core::{Chat, Core, CoreConfig, PrinterOptions, Project, ProviderKind, SecretBackend};
use hotend_slicer::Programs;

use crate::error::CliError;
use crate::{ProviderArg, SecretsArg};

/// The process profile of the built-in demo set (generic, untuned).
pub const DEMO_PROCESS_PROFILE: &str = "demo-0.20mm";

impl From<ProviderArg> for ProviderKind {
    fn from(provider: ProviderArg) -> Self {
        match provider {
            ProviderArg::Anthropic => Self::Anthropic,
            ProviderArg::Openai => Self::Openai,
            ProviderArg::Google => Self::Google,
            ProviderArg::Openrouter => Self::Openrouter,
            ProviderArg::Ollama => Self::Ollama,
        }
    }
}

/// The secret store a command uses: the `--secrets` flag, else `HOTEND_SECRETS`, else the
/// keychain.
pub fn secret_backend(choice: Option<SecretsArg>) -> SecretBackend {
    match choice {
        Some(SecretsArg::Keyring) => SecretBackend::Keyring,
        Some(SecretsArg::Env) => SecretBackend::Environment,
        Some(SecretsArg::File) => SecretBackend::File,
        None => SecretBackend::from_env(),
    }
}

/// The configuration of a product core on `data_dir`: the defaults, with the print verdict's
/// data revisions of this build's slicer integration ([`verdict_options`]).
pub fn core_config(
    data_dir: Option<PathBuf>,
    secrets: SecretBackend,
) -> Result<CoreConfig, CliError> {
    Ok(CoreConfig {
        data_dir,
        secrets,
        verdict: verdict_options()?,
        ..CoreConfig::default()
    })
}

/// The print verdict's options of a product core: the defaults, with the dry run's data
/// revisions from the slicer integration ([`hotend_slicer::verdict_data_revisions`]), the one
/// source every entry point uses, so that what a verdict or a slice was made for is the same
/// whichever command or window made or shows it.
pub fn verdict_options() -> Result<VerdictOptions, CliError> {
    Ok(VerdictOptions {
        data_revisions: hotend_slicer::verdict_data_revisions()
            .map_err(|error| CliError::setup(error.to_string()))?,
        ..VerdictOptions::default()
    })
}

/// Opens the core on the data directory in use.
pub async fn open_core(
    data_dir: Option<PathBuf>,
    secrets: SecretBackend,
) -> Result<Core, CliError> {
    let core = Core::open(core_config(data_dir, secrets)?).await?;
    tell_once(&core).await;
    Ok(core)
}

/// Says once, on standard error, which web research limits moved to new defaults when the
/// data folder was opened (`Core::research_limits_notice`); the window says it instead when
/// it is opened first.
async fn tell_once(core: &Core) {
    if let Ok(Some(line)) = core.research_limits_notice().await {
        eprintln!("{}", crate::render::clean(&line));
    }
}

/// Finds the project a command names: an id, the unique start of an id, or a name. Without
/// a reference, the most recently changed project.
pub async fn find_project(core: &Core, reference: Option<&str>) -> Result<Project, CliError> {
    let projects = core.projects_list().await?;
    let Some(reference) = reference else {
        return projects.into_iter().next().ok_or_else(|| {
            CliError::setup("there is no project yet; create one with `hotend project new <name>`")
        });
    };
    match lookup(&projects, reference) {
        Lookup::One(project) => Ok(project.clone()),
        Lookup::None => Err(CliError::setup(format!(
            "no project matches `{reference}`; `hotend project list` shows the projects"
        ))),
        Lookup::Ambiguous(ids) => Err(CliError::setup(format!(
            "`{reference}` matches several projects; name one by id: {}",
            ids.join(", ")
        ))),
    }
}

/// Like [`find_project`], but a reference that matches nothing becomes a new project of
/// that name. Returns whether it was created.
pub async fn find_or_create_project(
    core: &Core,
    reference: &str,
) -> Result<(Project, bool), CliError> {
    let projects = core.projects_list().await?;
    match lookup(&projects, reference) {
        Lookup::One(project) => Ok((project.clone(), false)),
        Lookup::None => Ok((core.project_create(reference).await?, true)),
        Lookup::Ambiguous(ids) => Err(CliError::setup(format!(
            "`{reference}` matches several projects; name one by id: {}",
            ids.join(", ")
        ))),
    }
}

/// The chat `reference` names in the project: its id, its name, or the start of its id.
/// Archived chats are found too; the core decides what may be done with them.
pub async fn find_chat(core: &Core, project_id: &str, reference: &str) -> Result<Chat, CliError> {
    let chats = core.project_get(project_id, None).await?.chats;
    match lookup(&chats, reference) {
        Lookup::One(chat) => Ok(chat.clone()),
        Lookup::None => Err(CliError::setup(format!(
            "no chat matches `{reference}`; `hotend chats list --all` shows the chats"
        ))),
        Lookup::Ambiguous(ids) => Err(CliError::setup(format!(
            "`{reference}` matches several chats; name one by id: {}",
            ids.join(", ")
        ))),
    }
}

/// The chat a `--chat` option names, or `None` for the project's active chat.
pub async fn chat_option(
    core: &Core,
    project_id: &str,
    reference: Option<&str>,
) -> Result<Option<Chat>, CliError> {
    match reference {
        Some(reference) => Ok(Some(find_chat(core, project_id, reference).await?)),
        None => Ok(None),
    }
}

/// Something found by id or by name.
trait Named {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
}

impl Named for Project {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Chat {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
}

enum Lookup<'a, T> {
    None,
    One(&'a T),
    Ambiguous(Vec<String>),
}

fn lookup<'a, T: Named>(items: &'a [T], reference: &str) -> Lookup<'a, T> {
    if let Some(exact) = items.iter().find(|p| p.id() == reference) {
        return Lookup::One(exact);
    }
    let by_name: Vec<&T> = items.iter().filter(|p| p.name() == reference).collect();
    // An id prefix must be long enough that a short name is not mistaken for one.
    let by_prefix: Vec<&T> = if reference.len() >= 8 {
        items
            .iter()
            .filter(|p| p.id().starts_with(reference))
            .collect()
    } else {
        Vec::new()
    };
    let matches = if by_name.is_empty() {
        by_prefix
    } else {
        by_name
    };
    match matches.as_slice() {
        [] => Lookup::None,
        [one] => Lookup::One(one),
        many => Lookup::Ambiguous(many.iter().map(|p| p.id().to_owned()).collect()),
    }
}

/// Installs the slicer backend into the core: the installed vendor slicers, or Hotend's
/// stand-in (estimates only, output not printable) when `stand_in` is set.
pub fn install_slicer(core: &Core, stand_in: bool) -> Result<(), CliError> {
    let programs = if stand_in {
        Programs::StandIn
    } else {
        Programs::Installed
    };
    hotend_slicer::install(core, programs).map_err(|error| CliError::setup(error.to_string()))
}

/// Opens the core like [`open_core`], with the simulated printer's clock set.
pub async fn open_core_with_printer(
    data_dir: Option<PathBuf>,
    printer: PrinterOptions,
) -> Result<Core, CliError> {
    let config = CoreConfig {
        printer,
        ..core_config(data_dir, SecretBackend::from_env())?
    };
    let core = Core::open(config).await?;
    tell_once(&core).await;
    Ok(core)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, name: &str) -> Project {
        Project {
            id: id.to_owned(),
            name: name.to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
            current_version: None,
            active_chat: id.to_owned(),
        }
    }

    /// Every core the command line opens carries the dry run's data revisions of the slicer
    /// integration, the keymap's among them: the same map the window's core is built with
    /// (its own test holds it to the same helper).
    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_command_lines_core_has_the_slicer_integrations_data_revisions() {
        let expected = hotend_slicer::verdict_data_revisions().unwrap();
        assert!(expected.contains_key("keymap"));
        let config = core_config(None, SecretBackend::Environment).unwrap();
        assert_eq!(config.verdict.data_revisions, expected);
        assert_eq!(verdict_options().unwrap().data_revisions, expected);
        assert_eq!(
            config.verdict.settings_read_wait,
            VerdictOptions::default().settings_read_wait
        );
    }

    #[test]
    fn a_project_is_found_by_id_name_or_a_long_id_prefix() {
        let projects = [
            project("0192f3a4-0000-7000-8000-000000000001", "Cable box"),
            project("0192f3a4-1111-7000-8000-000000000002", "Bracket"),
            project("0192ffff-2222-7000-8000-000000000003", "Bracket"),
        ];
        let id = |found: Lookup<'_, Project>| match found {
            Lookup::One(p) => p.id.clone(),
            Lookup::None => "none".into(),
            Lookup::Ambiguous(ids) => format!("{} matches", ids.len()),
        };
        assert_eq!(id(lookup(&projects, "Cable box")), projects[0].id);
        assert_eq!(id(lookup(&projects, &projects[1].id)), projects[1].id);
        assert_eq!(id(lookup(&projects, "0192f3a4-1")), projects[1].id);
        assert_eq!(id(lookup(&projects, "0192ffff")), projects[2].id);
        // Two projects share the name and the short prefix; a 4-character prefix is a name.
        assert_eq!(id(lookup(&projects, "Bracket")), "2 matches");
        assert_eq!(id(lookup(&projects, "0192f3a4")), "2 matches");
        assert_eq!(id(lookup(&projects, "0192")), "none");
        assert_eq!(id(lookup(&projects, "cable box")), "none");
    }
}
