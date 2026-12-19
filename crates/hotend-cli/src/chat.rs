//! `hotend chat`: one message to the real agent, with the user's own provider key.
//!
//! The key never passes through this program: the core reads it from the secret store and
//! adds it to the outbound request. Nothing here prints a key, and the agent process never
//! sees one.

use std::path::PathBuf;
use std::sync::Arc;

use hotend_core::{
    AgentCommand, Core, CoreConfig, CoreError, MemorySecretStore, ProviderKind, ProviderSettings,
    PythonRuntime, RunEvent, SecretBackend, StopReason,
};

use crate::commands::{KeyState, backend_name, env_names, key_states};
use crate::error::CliError;
use crate::render::{self, StreamPrinter};
use crate::{ChatArgs, app, research};

/// The provider slot used for a scripted run: the one provider that takes no key. The
/// scripted agent sends no request to it or to anyone.
const SCRIPT_PROVIDER: ProviderKind = ProviderKind::Ollama;

pub async fn run(args: ChatArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let mut backend = app::secret_backend(args.secrets.secrets);
    // A conversation lives through many builds: the spare engine is on, as in the window,
    // unless HOTEND_SPARE_ENGINE=off. One-shot commands keep it off.
    let mut config = CoreConfig {
        data_dir,
        verdict: app::verdict_options()?,
        jobs: hotend_core::JobConfig::long_lived(),
        review_cycle: args.review_rounds.is_some(),
        review_fix_rounds: args.review_rounds,
        review_selective: args.review_selective.then_some(true),
        ..CoreConfig::default()
    };
    if let Some(script) = &args.script {
        // A scripted run needs no key and must not touch the keychain.
        backend = SecretBackend::Custom(Arc::new(MemorySecretStore::default()));
        let runtime = PythonRuntime::discover().await.map_err(CoreError::from)?;
        config.agent = Some(scripted_agent(&runtime, script)?);
        config.runtime = Some(runtime);
    }
    config.secrets = backend.clone();
    let core = Core::open(config).await?;

    let saved = core.settings_get().await?;
    let mut settings = saved.clone();
    if let (Some(provider), Some(model)) = (args.provider, args.model) {
        settings.provider = Some(ProviderSettings {
            kind: provider.into(),
            model,
        });
    }
    if args.script.is_some() {
        settings.provider = Some(ProviderSettings {
            kind: SCRIPT_PROVIDER,
            model: "scripted".to_owned(),
        });
    }
    if let Some(max_turns) = args.max_turns {
        settings.max_turns = max_turns;
    }
    args.message_limits.apply(&mut settings);
    let Some(provider) = settings.provider.clone() else {
        return Err(CliError::setup(
            "no AI provider is chosen yet: add --provider <anthropic|openai|google|openrouter|\
             ollama> --model <id> (they are remembered for the next message)",
        ));
    };
    // A scripted run temporarily replaces the provider and message limits.
    // Finish all fallible setup before installing those temporary settings.
    let replay_settings = if args.script.is_some() {
        Some(settings)
    } else {
        core.settings_set(settings).await?;
        None
    };
    require_key(&backend, provider.kind).await?;

    let (project, created) = app::find_or_create_project(&core, &args.project).await?;
    let verb = if created {
        "created project"
    } else {
        "project"
    };
    eprintln!("{verb} {}  {}", project.id, render::clean(&project.name));
    match &args.script {
        Some(script) => eprintln!(
            "SCRIPTED RUN: the agent replays `{}`. No model is asked, no key is used, nothing \
             is sent.\n",
            render::clean(script)
        ),
        None if provider.kind.rule().env_vars.is_empty() => eprintln!(
            "provider {} / {} (local, no key); press Ctrl-C to stop\n",
            provider.kind.as_str(),
            render::clean(&provider.model)
        ),
        None => eprintln!(
            "provider {} / {}; key from the {} store; press Ctrl-C to stop\n",
            provider.kind.as_str(),
            render::clean(&provider.model),
            backend_name(&backend)
        ),
    }
    if args.script.is_none()
        && let Some(line) = research::chat_line(&core.research_status(&project.id).await?)
    {
        eprintln!("{line}\n");
    }
    // The slice tool works when a slicer is installed; without one it answers with the
    // reason, which the agent can pass on.
    app::install_slicer(&core, false)?;

    let chat = app::chat_option(&core, &project.id, args.chat.chat.as_deref()).await?;
    let chat_id = chat.as_ref().map(|chat| chat.id.clone());
    let before = chat
        .as_ref()
        .map_or(project.current_version, |chat| chat.current_version);
    if let Some(rounds) = args.review_rounds {
        let (mode, rounds) = if args.review_selective || saved.review.selective {
            ("Selective", rounds.min(1))
        } else {
            ("Desktop", rounds)
        };
        eprintln!(
            "{mode} review requested. Correction limit {rounds}. Your configured reviewer may receive design context and charge for requests."
        );
    }
    if let Some(replay) = replay_settings {
        core.settings_set(replay).await?;
    }
    let outcome = stream(
        &core,
        &project.id,
        chat_id.as_deref(),
        &args.text,
        args.review_rounds.is_some(),
    )
    .await;
    if args.script.is_some() {
        // The placeholder provider of a scripted run is not the user's choice.
        core.settings_set(saved).await?;
    }
    let outcome = outcome?;
    let detail = core.project_get(&project.id, chat_id.as_deref()).await?;
    let made = detail
        .versions
        .iter()
        .filter(|v| before.is_none_or(|b| v.number > b))
        .count();
    eprintln!();
    if let Some(usage) = &outcome.usage {
        eprintln!("{}", render::usage_line(usage));
    }
    if let Some(event) = &outcome.research {
        eprint!("{}", research::run_summary(event));
    }
    match detail.project.current_version {
        Some(number) => {
            let dir = core.version_get(&project.id, number).await?.dir;
            eprintln!(
                "{made} new version(s); current version {number}: {}",
                dir.display()
            );
        }
        None => eprintln!("the project has no version yet"),
    }
    if outcome.answer_cut {
        eprintln!("HOTEND_ANSWER_CUT=1");
    }
    if let Some(summary) = &outcome.review {
        if summary["reason"] == "provider_quota" {
            eprintln!("{}", hotend_core::review_cycle::FIX_PROVIDER_QUOTA);
        }
        eprintln!("HOTEND_REVIEW_JSON={summary}");
    }
    match outcome.end {
        RunEvent::Finished {
            stop_reason: StopReason::Done,
            ..
        } => Ok(()),
        RunEvent::Finished {
            stop_reason: StopReason::Budget,
            ..
        } => {
            eprintln!(
                "the agent used all its turns for this message; send another message to let \
                 it continue (or raise --max-turns)"
            );
            Ok(())
        }
        RunEvent::Finished {
            stop_reason: StopReason::Cancelled,
            ..
        } => Err(CliError::failed("stopped")),
        RunEvent::Finished { error, .. } => Err(CliError::failed(format!(
            "the run ended with an error: {}",
            render::clean(&error.unwrap_or_else(|| "no detail was given".to_owned()))
        ))),
        RunEvent::Failed { code, message } => Err(CliError::failed(format!(
            "the run failed ({code}): {}",
            render::clean(&message)
        ))),
        RunEvent::Agent { .. } => Err(CliError::failed("the run ended without a final event")),
    }
}

/// The real agent started in scripted mode (PROTOCOL.md section 5.2). A script file must be
/// readable inside the agent's sandbox, so its folder joins the read-only view.
fn scripted_agent(runtime: &PythonRuntime, script: &str) -> Result<AgentCommand, CliError> {
    let mut agent = AgentCommand::python_module(runtime);
    let source = if script.starts_with("builtin:") {
        script.to_owned()
    } else {
        let path = std::fs::canonicalize(script).map_err(|error| {
            CliError::setup(format!("cannot read the script {script}: {error}"))
        })?;
        if let Some(folder) = path.parent() {
            agent.read_only.push(folder.to_path_buf());
        }
        path.display().to_string()
    };
    agent.args.extend(["--script".to_owned(), source]);
    Ok(agent)
}

/// Fails early, with the fix, when the chosen provider has no key in the chosen store.
async fn require_key(backend: &SecretBackend, kind: ProviderKind) -> Result<(), CliError> {
    let states = key_states(backend).await;
    let state = states
        .into_iter()
        .find(|(provider, _)| *provider == kind)
        .map(|(_, state)| state);
    let name = kind.as_str();
    match state {
        Some(KeyState::Set | KeyState::NotNeeded) => Ok(()),
        Some(KeyState::Unavailable(reason)) => Err(CliError::setup(reason)),
        _ if matches!(backend, SecretBackend::Environment) => Err(CliError::setup(format!(
            "no {name} key in the environment: set {} and run the command again",
            env_names(kind)
        ))),
        _ => Err(CliError::setup(format!(
            "no {name} key is stored: run `hotend key set {name}`, or put the key in {} and \
             add `--secrets env`",
            env_names(kind)
        ))),
    }
}

/// How a streamed run ended.
pub struct Streamed {
    /// The final event: `Finished` or `Failed`.
    pub end: RunEvent,
    pub usage: Option<serde_json::Value>,
    /// What the run looked up on the web, when it did (the core's `research` event).
    pub research: Option<serde_json::Value>,
    pub review: Option<serde_json::Value>,
    pub answer_cut: bool,
}

/// Sends the message and prints the agent's text and tool activity as it happens. Ctrl-C
/// asks the run to stop; the core stops the agent process if it does not.
async fn stream(
    core: &Core,
    project_id: &str,
    chat_id: Option<&str>,
    text: &str,
    review: bool,
) -> Result<Streamed, CliError> {
    let mut run = core.message_send(project_id, chat_id, text).await?;
    let mut printer = StreamPrinter::default();
    let mut cancelled = false;
    let mut answer_cut = false;
    let end = loop {
        tokio::select! {
            event = run.next() => match event {
                Some(RunEvent::Agent { event }) => {
                    answer_cut |= event["type"] == "answer_cut";
                    printer.event(&event);
                },
                Some(end) => break end,
                None => break RunEvent::Failed {
                    code: "closed".to_owned(),
                    message: "the event stream closed before the run ended".to_owned(),
                },
            },
            signal = tokio::signal::ctrl_c(), if !cancelled => {
                cancelled = true;
                printer.finish();
                if signal.is_ok() {
                    eprintln!("stopping the agent...");
                    core.run_cancel(&run.run_id).await;
                }
            }
        }
    };
    printer.finish();
    let review = if review {
        let wait = run.review_result();
        tokio::pin!(wait);
        let result = loop {
            tokio::select! {
                result = &mut wait => break result.map_err(|_| CliError::failed("review ended without a result"))?,
                signal = tokio::signal::ctrl_c(), if !cancelled => {
                    cancelled = true;
                    if signal.is_ok() && let Some(cycle) = core.review_cycle_of(project_id) {
                        eprintln!("stopping review...");
                        core.run_cancel(&cycle.cycle_id).await;
                    }
                }
            }
        };
        Some(review_json(result.as_ref())?)
    } else {
        None
    };
    Ok(Streamed {
        answer_cut,
        review,
        end,
        usage: printer.usage,
        research: printer.research,
    })
}

/// Emit counts and known status codes only. The maker can read the actual doubts in their project.
fn review_json(
    step: Option<&hotend_core::review_cycle::Step>,
) -> Result<serde_json::Value, CliError> {
    use hotend_core::review_cycle::Step;
    use serde_json::json;
    Ok(match step {
        None => json!({"end":"not_started"}),
        Some(Step::Waiting { why, .. }) => json!({"end":"waiting","why":why}),
        Some(Step::Ended { summary }) => {
            let mut value = json!({
                "end":summary.end, "from":summary.from, "to":summary.to,
                "reviews":summary.reviews,"fixes":summary.fixes, "found":summary.found,
                "input_tokens":summary.input_tokens,"output_tokens":summary.output_tokens,
                "open": summary.open.len(), "questions":summary.questions.len()
            });
            if summary.fix_provider_quota {
                value["reason"] = json!("provider_quota");
            }
            if let Some(cents) = summary.cents {
                value["cents"] = json!(cents);
            }
            value
        }
        Some(_) => return Err(CliError::failed("review did not reach a terminal state")),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hotend_core::review_cycle::{Step, Summary, Waits};
    use serde_json::json;

    #[test]
    fn quota_failure_reports_only_the_code() {
        let step = Step::Ended {
            summary: Box::new(Summary {
                end: "fix_failed".into(),
                sentence: "private".into(),
                fix_provider_quota: true,
                ..Summary::default()
            }),
        };
        let record = review_json(Some(&step)).unwrap();
        assert_eq!(record["end"], "fix_failed");
        assert_eq!(record["reason"], "provider_quota");
        assert!(!record.to_string().contains("private"));
    }

    #[test]
    fn the_review_record_reports_usage_without_the_makers_or_reviewers_words() {
        assert_eq!(review_json(None).unwrap(), json!({"end":"not_started"}));
        let waiting = Step::Waiting {
            why: Waits::FailedFiles,
            line: "private".into(),
        };
        assert_eq!(
            review_json(Some(&waiting)).unwrap(),
            json!({"end":"waiting","why":"failed_files"})
        );
        let step = Step::Ended {
            summary: Box::new(Summary {
                end: "report_only".into(),
                sentence: "private".into(),
                from: 1,
                to: 1,
                reviews: 1,
                found: 1,
                open: vec!["private".into()],
                input_tokens: 890,
                output_tokens: 130,
                ..Summary::default()
            }),
        };
        assert_eq!(
            review_json(Some(&step)).unwrap(),
            json!({
                "end":"report_only","from":1,"to":1,"reviews":1,"found":1,
                "fixes":0,"open":1,"questions":0,"input_tokens":890,"output_tokens":130
            })
        );
        assert!(review_json(Some(&Step::Preparing { version: 1 })).is_err());
    }
}
