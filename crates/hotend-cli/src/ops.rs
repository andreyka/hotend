//! The commands for what a version is and how it prints: parameters, measurements,
//! versions, questions, settings, the audit log, print preparation, gauges and
//! calibration. Each reads its arguments, makes one call into the core and prints the
//! result, as a table or as JSON.

use std::collections::BTreeMap;
use std::path::PathBuf;

use hotend_core::engine::EngineStatus;
use hotend_core::gateway::render as report;
use hotend_core::{
    CardRef, GaugeFeature, GaugeReading, PrepareOptions, ProviderKind, ProviderSettings,
    SecretBackend,
};
use serde_json::Value;

use crate::error::CliError;
use crate::{
    AuditArgs, BriefArgs, CalibrateArgs, GaugeArgs, MeasureArgs, ParamCommand, PrepareArgs,
    ProjectArg, RevertArgs, SettingsCommand, TimelineArgs, app, render, research, table,
};

fn print_json(value: &impl serde::Serialize) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| CliError::failed(e.to_string()))?;
    println!("{text}");
    Ok(())
}

async fn open(data_dir: Option<PathBuf>) -> Result<hotend_core::Core, CliError> {
    app::open_core(data_dir, SecretBackend::from_env()).await
}

/// Parses `name=value` with a value of type `T`.
fn pair<T: std::str::FromStr>(text: &str, what: &str) -> Result<(String, T), CliError> {
    text.split_once('=')
        .and_then(|(name, value)| Some((name.trim().to_owned(), value.trim().parse().ok()?)))
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| CliError::setup(format!("`{text}` is not {what}")))
}

pub async fn rebuild(
    project: ProjectArg,
    chat: crate::ChatArg,
    json: bool,
    data_dir: Option<PathBuf>,
) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = app::find_project(&core, project.project.as_deref()).await?;
    let chat = app::chat_option(&core, &project.id, chat.chat.as_deref()).await?;
    let before = chat
        .as_ref()
        .map_or(project.current_version, |c| c.current_version);
    let version = before.ok_or_else(|| CliError::setup("There is no saved design to rebuild."))?;
    let outcome = core
        .version_rebuild(
            &project.id,
            Some(
                chat.as_ref()
                    .map_or(project.active_chat.as_str(), |c| c.id.as_str()),
            ),
            version,
        )
        .await?;
    show_build(&outcome, before, json)
}

pub async fn param(command: ParamCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let ParamCommand::Set {
        name,
        value,
        project,
        chat,
        json,
    } = command;
    let core = open(data_dir).await?;
    let project = app::find_project(&core, project.project.as_deref()).await?;
    let chat = app::chat_option(&core, &project.id, chat.chat.as_deref()).await?;
    let before = chat
        .as_ref()
        .map_or(project.current_version, |chat| chat.current_version);
    let outcome = core
        .parameter_set(
            &project.id,
            chat.as_ref().map(|chat| chat.id.as_str()),
            &name,
            value,
        )
        .await?;
    show_build(&outcome, before, json)
}

fn show_build(
    outcome: &hotend_core::modeling::BuildReport,
    before: Option<u32>,
    json: bool,
) -> Result<(), CliError> {
    if json {
        print_json(outcome)?;
    } else {
        print!("{}", render::clean(&report::build_report(outcome, before)));
    }
    if outcome.version.is_some() && outcome.result.status == EngineStatus::Ok {
        Ok(())
    } else {
        Err(CliError::Reported)
    }
}

pub async fn measure(args: MeasureArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let queries: Vec<Value> = args
        .queries
        .iter()
        .map(|text| {
            serde_json::from_str::<Value>(text)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| {
                    CliError::setup(format!(
                        "`--query {text}` is not a JSON object, for example \
                         --query '{{\"kind\": \"volume\", \"part\": \"lid\"}}'"
                    ))
                })
        })
        .collect::<Result<_, _>>()?;
    let core = open(data_dir).await?;
    let project = app::find_project(&core, args.project.project.as_deref()).await?;
    let chat = app::chat_option(&core, &project.id, args.chat.chat.as_deref()).await?;
    let results = core
        .measure_run(
            &project.id,
            chat.as_ref().map(|chat| chat.id.as_str()),
            queries,
        )
        .await?;
    if args.json {
        return print_json(&results);
    }
    for result in &results {
        println!("{}", render::clean(&result.to_string()));
    }
    Ok(())
}

pub async fn versions(
    project: ProjectArg,
    json: bool,
    data_dir: Option<PathBuf>,
) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = app::find_project(&core, project.project.as_deref()).await?;
    let versions = core.versions_list(&project.id).await?;
    if json {
        return print_json(&versions);
    }
    println!("project {}  {}", project.id, render::clean(&project.name));
    if versions.is_empty() {
        println!("no versions yet");
    } else {
        println!("versions (* = current):");
        print!(
            "{}",
            render::versions_table(&versions, project.current_version)
        );
    }
    Ok(())
}

pub async fn revert(args: RevertArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = app::find_project(&core, args.project.project.as_deref()).await?;
    let chat = app::chat_option(&core, &project.id, args.chat.chat.as_deref()).await?;
    let version = core
        .version_revert(
            &project.id,
            chat.as_ref().map(|chat| chat.id.as_str()),
            args.version,
        )
        .await?;
    println!(
        "version {} is the current version of {} again; no version was changed or removed",
        version.number,
        render::clean(&project.name)
    );
    Ok(())
}

pub async fn questions(
    project: ProjectArg,
    json: bool,
    data_dir: Option<PathBuf>,
) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = app::find_project(&core, project.project.as_deref()).await?;
    let questions = core.questions_list(&project.id, None).await?;
    if json {
        return print_json(&questions);
    }
    if questions.is_empty() {
        println!("no open questions: nothing the contract requires rests on a guess");
    }
    for question in &questions {
        println!(
            "[{}] {}",
            render::clean(&question.requirement),
            render::clean(&question.text)
        );
        // A number from the web comes with its page and quote, as text.
        if let Some(number) = &question.web {
            print!("{}", research::web_number_lines(number, "    "));
        }
    }
    Ok(())
}

/// The design reviewer, for `hotend settings get`: whether it is on, its model, its rounds and
/// what one review costs.
fn reviewer_line(settings: &hotend_core::Settings) -> String {
    use hotend_core::review;
    let Some(provider) = review::reviewer(settings) else {
        return "none: it needs a model that takes pictures (`hotend settings set \
                --reviewer-provider ... --reviewer-model ...`)"
            .to_owned();
    };
    if !settings.review.on() {
        return if settings.review.withdrawn {
            "off: you turned design reviews off earlier (`hotend settings set --reviews on`)"
                .to_owned()
        } else {
            "off (`hotend settings set --reviews on`)".to_owned()
        };
    }
    let (mode, rounds) = if settings.review.selective {
        ("selective", settings.review.fix_rounds.min(1))
    } else {
        ("on", settings.review.fix_rounds)
    };
    format!(
        "{mode}, {} / {}{}. Correction limit {rounds}. {}",
        provider.kind.as_str(),
        render::clean(&provider.model),
        if settings.review.provider.is_none() {
            " (the designer's own model)"
        } else {
            ""
        },
        review::cost_sentence(provider.kind, &provider.model)
    )
}

pub async fn settings(command: SettingsCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    match command {
        SettingsCommand::Show { json } => {
            // With the slicer's table known a stored family that contradicts it is repaired
            // (`Core::repair_material_family`), and the note below says so.
            app::install_slicer(&core, false)?;
            let settings = core.settings_get().await?;
            if json {
                return print_json(&settings);
            }
            let provider = settings.provider.as_ref().map_or_else(
                || "not chosen".to_owned(),
                |p| format!("{} / {}", p.kind.as_str(), render::clean(&p.model)),
            );
            println!("provider and model: {provider}");
            println!(
                "effort:             {} (sent only to Anthropic models documented to accept it)",
                settings.effort.as_str()
            );
            println!("printer:            {}", settings.printer_id);
            println!(
                "material:           {} ({})",
                render::clean(&settings.material.id),
                render::clean(&settings.material.family)
            );
            if let Some(note) = core.settings_note().await? {
                println!("note:               {}", render::clean(&note));
            }
            println!(
                "build plate:        {}",
                settings.plate_type.as_deref().map_or_else(
                    || "not chosen (`hotend settings set --plate-type ...`)".to_owned(),
                    render::clean
                )
            );
            println!(
                "nozzle:             {}",
                settings.nozzle_diameter_mm.map_or_else(
                    || "0.4 mm (assumed: `hotend settings set --nozzle <mm>`)".to_owned(),
                    |size| format!("{size} mm")
                )
            );
            println!(
                "spool:              slot {}, colour {}{}{}",
                render::clean(&settings.spool.slot),
                render::clean(settings.spool.colour_or_assumed()),
                if settings.spool.colour.is_none() {
                    " (assumed: `hotend settings set --spool-colour #rrggbb`)"
                } else {
                    ""
                },
                if settings.spool.silk { ", silk" } else { "" }
            );
            println!(
                "hand-off folder:    {}",
                settings.handoff_folder.as_deref().map_or_else(
                    || "not chosen: Hotend's own folder in the data folder (under WSL choose \
                        one on a Windows drive: `hotend settings set --handoff-folder ...`)"
                        .to_owned(),
                    |folder| render::clean(&folder.display().to_string())
                )
            );
            println!(
                "plate previews:     {}{}",
                match settings.previews_effective() {
                    hotend_core::PreviewsMode::Slicer =>
                        "the slicer's own (none from a headless Linux Bambu Studio; \
                         `hotend settings set --previews hotend-made`)",
                    hotend_core::PreviewsMode::HotendMade =>
                        "made by Hotend in the spool's colour when the slicer drew none",
                },
                if settings.previews_chosen {
                    ""
                } else {
                    " (not chosen: `hotend settings set --previews slicer|hotend-made`)"
                }
            );
            println!("turns per message:  {}", settings.max_turns);
            if let Some(n) = settings.max_message_requests {
                println!(
                    "request limit:      {n} per message including automatic review and fixes"
                );
            }
            if let Some(n) = settings.max_message_cents {
                println!(
                    "token reservation:  {n} US cents per message including automatic review and fixes (excludes fees)"
                );
            }
            println!("design reviewer:    {}", reviewer_line(&settings));
            let web = &settings.research;
            println!(
                "web research:       {}; {} searches and {} pages per message, {} and {} per \
                 project; source: {} (`hotend research status`)",
                match (
                    hotend_core::research::consent_covers(web, web.source),
                    web.default_on,
                ) {
                    _ if web.source == hotend_core::SearchSource::Off => "off",
                    (false, _) => "not agreed to yet",
                    (true, true) => "on for projects that do not say otherwise",
                    (true, false) => "off unless a project switches it on",
                },
                web.searches_per_turn,
                web.fetches_per_turn,
                web.searches_per_project,
                web.fetches_per_project,
                crate::research::source_word(web.source),
            );
            for (kind, path) in &settings.slicer_executables {
                println!("slicer {kind}: {}", path.display());
            }
            println!(
                "printer status:     {}",
                crate::printer::setup_line(&core.printer_lan_get().await?)
            );
            Ok(())
        }
        SettingsCommand::Set(set) => {
            let crate::SettingsSet {
                printer,
                material,
                family,
                density,
                plate_type,
                nozzle,
                spool_colour,
                spool_slot,
                provider,
                model,
                effort,
                max_turns,
                message_limits,
                reviewer_provider,
                reviewer_model,
                reviewer_same,
                reviews,
                review_rounds,
                slicer,
                handoff_folder,
                clear_handoff_folder,
                previews,
                printer_lan_ip,
                printer_serial,
                clear_printer_lan,
                json,
            } = *set;
            // The printer's address is checked first too: one that cannot be used changes
            // nothing at all.
            let printer_lan = match (&printer_lan_ip, &printer_serial) {
                (Some(ip), Some(serial)) => Some(
                    hotend_core::PrinterLanAddress::new(ip, serial).map_err(|error| {
                        CliError::setup(format!("{error}; the settings were not changed"))
                    })?,
                ),
                _ => None,
            };
            // The settings as they were, read before anything is changed.
            let previous = core.settings_get().await?;
            // A hand-off folder is checked first, as a hand-off would use it on this host:
            // one that cannot be used changes nothing at all, the slicer included.
            if let Some(folder) = &handoff_folder {
                core.set_handoff_host(hotend_core::HostKind::detect());
                if let Err(error) = core.handoff_folder_check(folder).await {
                    return Err(CliError::setup(format!(
                        "{}; the settings were not changed",
                        render::clean(&error.to_string())
                    )));
                }
            }
            // The core checks a material against the slicer's table of profiles, which it
            // knows once the slicer backend is installed.
            if slicer.is_some() || material.is_some() || printer.is_some() || family.is_some() {
                app::install_slicer(&core, false)?;
            }
            // The slicer next: choosing one may switch the printer to one it slices for. It is
            // saved with everything else below, at once, or not at all.
            let mut settings = previous.clone();
            if let Some(choice) = slicer {
                let (kind, executable) = match choice.split_once('=') {
                    Some((kind, path)) => (kind.to_owned(), Some(PathBuf::from(path))),
                    None => (choice, None),
                };
                settings = core
                    .slicer_choice(settings, &kind, executable)
                    .await
                    .map_err(|error| not_changed(&error))?;
            }
            if let Some(printer) = printer {
                settings.printer_id = printer;
            }
            // The core settles the material's family: with a table of slicer profiles for the
            // printer it comes from the table, and a family given must agree with it.
            let source = match (&material, &family) {
                (Some(_), Some(_)) => hotend_core::FamilySource::Given,
                (None, Some(_)) => hotend_core::FamilySource::GivenAlone,
                (_, None) => hotend_core::FamilySource::Carried,
            };
            if let Some(material) = material {
                settings.material.id = material;
            }
            if let Some(family) = &family {
                settings.material.family = family.clone();
            }
            if let Some(density) = density {
                settings.material.density_g_cm3 = Some(density);
            }
            if let Some(nozzle) = nozzle {
                settings.nozzle_diameter_mm = Some(nozzle);
            }
            if let Some(colour) = spool_colour {
                settings.spool.colour = Some(colour);
            }
            if let Some(slot) = spool_slot {
                // The command line spells the outside holders with dashes, the settings
                // with underscores.
                settings.spool.slot = match slot.as_str() {
                    "external-main" => "external_main".to_owned(),
                    "external-auxiliary" => "external_auxiliary".to_owned(),
                    _ => slot,
                };
            }
            if let Some(plate_type) = plate_type {
                settings.plate_type = Some(plate_type);
            }
            if let (Some(provider), Some(model)) = (provider, model) {
                settings.provider = Some(ProviderSettings {
                    kind: ProviderKind::from(provider),
                    model,
                });
            }
            if let Some(effort) = effort {
                settings.effort = effort.into();
            }
            message_limits.apply(&mut settings);
            if let Some(max_turns) = max_turns {
                settings.max_turns = max_turns;
            }
            if let (Some(provider), Some(model)) = (reviewer_provider, reviewer_model) {
                settings.review.provider = Some(ProviderSettings {
                    kind: ProviderKind::from(provider),
                    model,
                });
            }
            if reviewer_same {
                settings.review.provider = None;
            }
            if let Some(reviews) = reviews {
                reviews.apply(&mut settings);
            }
            if let Some(rounds) = review_rounds {
                settings.review.fix_rounds = rounds;
            }
            if clear_handoff_folder {
                settings.handoff_folder = None;
            }
            if let Some(folder) = handoff_folder {
                settings.handoff_folder = Some(folder);
            }
            if let Some(previews) = previews {
                settings.previews = previews.into();
                settings.previews_chosen = true;
            }
            // Settings the core refuses leave them as they were before this command, the
            // slicer chosen above included: nothing was saved yet.
            let note = core
                .settings_save(settings, source)
                .await
                .map_err(|error| not_changed(&error))?;
            let settings = core.settings_get().await?;
            if clear_printer_lan {
                core.printer_lan_clear().await?;
            }
            if let Some(address) = &printer_lan {
                core.printer_lan_set(&address.ip, &address.serial).await?;
            }
            if json {
                return print_json(&settings);
            }
            println!("settings saved");
            // A family taken from the slicer's table in place of the one before is said.
            if let Some(note) = note {
                println!("note: {}", render::clean(&note));
            } else if settings.material.id == previous.material.id
                && settings.material.family != previous.material.family
                && family.is_none()
            {
                println!(
                    "note: the family of material `{}` on printer {} is {}, from the slicer's \
                     table (it was {})",
                    render::clean(&settings.material.id),
                    render::clean(&settings.printer_id),
                    render::clean(&settings.material.family),
                    render::clean(&previous.material.family)
                );
            }
            if printer_lan.is_some() {
                println!(
                    "printer status: `hotend printer status` reads it (read-only) and first \
                     asks you to confirm the printer's certificate"
                );
            }
            Ok(())
        }
        SettingsCommand::Slicers { json } => {
            app::install_slicer(&core, false)?;
            let slicers = core.slicers_list().await?;
            if json {
                return print_json(&slicers);
            }
            let printer = core.settings_get().await?.printer_id;
            let rows: Vec<Vec<String>> = slicers
                .iter()
                .map(|slicer| {
                    vec![
                        slicer.kind.clone(),
                        slicer.version.clone().unwrap_or_else(|| "-".to_owned()),
                        slicer.verdict.clone(),
                        slicer.printers.join(", "),
                        if slicer.printers.contains(&printer) {
                            "in use"
                        } else {
                            ""
                        }
                        .to_owned(),
                        slicer
                            .path
                            .as_ref()
                            .map_or_else(|| "not found".to_owned(), |p| p.display().to_string()),
                    ]
                })
                .collect();
            print!(
                "{}",
                table::render(
                    &["slicer", "version", "policy", "printers", "", "program"],
                    &rows
                )
            );
            println!(
                "choose one with `hotend settings set --slicer <slicer>[=<program>]`; the \
                 printer in the settings decides which slicer a slice runs"
            );
            Ok(())
        }
    }
}

pub async fn audit(args: AuditArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = match (&args.project.project, args.all) {
        (None, true) => None,
        (reference, _) => Some(app::find_project(&core, reference.as_deref()).await?.id),
    };
    let entries = core.audit_log(project.as_deref(), args.limit).await?;
    if args.json {
        return print_json(&entries);
    }
    let rows: Vec<Vec<String>> = entries
        .iter()
        .map(|entry| {
            vec![
                entry.id.to_string(),
                entry.kind.clone(),
                render::shorten(&render::clean(&entry.name), 28),
                render::shorten(&render::clean(&entry.outcome), 24),
                render::shorten(&render::clean(&entry.detail.to_string()), 60),
            ]
        })
        .collect();
    print!(
        "{}",
        table::render(&["id", "kind", "name", "outcome", "detail"], &rows)
    );
    Ok(())
}

/// `hotend brief [PROJECT]`: the printer and material brief, byte for byte as a message
/// sends it (no newline is added).
pub async fn brief(args: BriefArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    use std::io::Write;
    let core = open(data_dir).await?;
    if let Some(project) = args.project.as_deref() {
        app::find_project(&core, Some(project)).await?;
    }
    let block = core.brief().await?;
    let mut out = std::io::stdout().lock();
    out.write_all(block.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| CliError::Failed(format!("the brief could not be written: {error}")))?;
    Ok(())
}

pub async fn timeline(args: TimelineArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = open(data_dir).await?;
    let project = app::find_project(&core, args.project.as_deref()).await?;
    let timeline = core.timeline_get(&project.id).await?;
    if args.json {
        return print_json(&serde_json::json!({
            "project_id": timeline.project_id,
            "dropped": timeline.dropped,
            "runs": timeline_runs(&timeline),
            "totals": timeline_totals(&timeline),
            "rows": timeline.rows,
        }));
    }
    for line in timeline_lines(&project.name, &timeline, args.slowest) {
        println!("{line}");
    }
    Ok(())
}

/// One agent run of a timeline: how long until the model's first text, the whole run, and
/// its tool steps together (the core's own calls included).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RunStat {
    pub run_id: String,
    pub ok: bool,
    pub first_text_ms: Option<u64>,
    pub duration_ms: u64,
    pub tools_ms: u64,
}

impl RunStat {
    /// The time the run spent outside its tool steps: waiting for the model, mostly.
    pub fn model_wait_ms(&self) -> u64 {
        self.duration_ms.saturating_sub(self.tools_ms)
    }
}

/// The runs of a timeline, oldest first.
pub fn timeline_runs(timeline: &hotend_core::store::Timeline) -> Vec<RunStat> {
    use hotend_core::store::StepKind;
    timeline
        .rows
        .iter()
        .filter(|row| row.kind == StepKind::Run)
        .filter_map(|run| {
            let id = run.run_id.as_deref()?;
            let of = |kind: StepKind| {
                timeline
                    .rows
                    .iter()
                    .filter(move |row| row.kind == kind && row.run_id.as_deref() == Some(id))
            };
            Some(RunStat {
                run_id: id.to_owned(),
                ok: run.ok,
                first_text_ms: of(StepKind::FirstText).next().and_then(|row| row.start_ms),
                duration_ms: run.duration_ms,
                tools_ms: of(StepKind::Tool).map(|row| row.duration_ms).sum(),
            })
        })
        .collect()
}

/// The median and the largest of some durations; `None` without any.
fn median_and_worst(mut values: Vec<u64>) -> Option<(u64, u64)> {
    values.sort_unstable();
    let worst = *values.last()?;
    let mid = values.len() / 2;
    let median = if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2
    } else {
        values[mid]
    };
    Some((median, worst))
}

/// Per kind: the number of steps and their total duration in ms, longest total first.
pub fn timeline_totals(timeline: &hotend_core::store::Timeline) -> Vec<serde_json::Value> {
    let mut totals: std::collections::BTreeMap<&'static str, (u64, u64)> =
        std::collections::BTreeMap::new();
    for row in &timeline.rows {
        let entry = totals.entry(row.kind.as_str()).or_default();
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(row.duration_ms);
    }
    let mut totals: Vec<(&str, (u64, u64))> = totals.into_iter().collect();
    totals.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
    totals
        .into_iter()
        .map(|(kind, (count, total_ms))| {
            serde_json::json!({"kind": kind, "count": count, "total_ms": total_ms})
        })
        .collect()
}

/// The timeline for a person: totals per kind, then the slowest steps first.
pub fn timeline_lines(
    name: &str,
    timeline: &hotend_core::store::Timeline,
    slowest: usize,
) -> Vec<String> {
    let mut lines = vec![format!(
        "timeline of {}: {} step(s){}",
        render::clean(name),
        timeline.rows.len(),
        if timeline.dropped > 0 {
            format!(", {} older step(s) dropped", timeline.dropped)
        } else {
            String::new()
        }
    )];
    if timeline.rows.is_empty() {
        return lines;
    }
    let runs = timeline_runs(timeline);
    lines.push(format!(
        "runs: {} ({} ended without an error)",
        runs.len(),
        runs.iter().filter(|run| run.ok).count()
    ));
    for (label, values) in [
        (
            "time to the first text",
            runs.iter()
                .filter_map(|run| run.first_text_ms)
                .collect::<Vec<_>>(),
        ),
        (
            "run length",
            runs.iter().map(|run| run.duration_ms).collect(),
        ),
        (
            "model wait (run minus its tool steps)",
            runs.iter().map(RunStat::model_wait_ms).collect(),
        ),
    ] {
        if let Some((median, worst)) = median_and_worst(values) {
            lines.push(format!(
                "  {label}: median {}, worst {}",
                seconds(median),
                seconds(worst)
            ));
        }
    }
    lines.push("totals per kind (longest first):".to_owned());
    let rows: Vec<Vec<String>> = timeline_totals(timeline)
        .iter()
        .map(|total| {
            vec![
                total["kind"].as_str().unwrap_or("").to_owned(),
                total["count"].to_string(),
                seconds(total["total_ms"].as_u64().unwrap_or(0)),
            ]
        })
        .collect();
    lines.extend(
        table::render(&["kind", "steps", "total"], &rows)
            .lines()
            .map(str::to_owned),
    );
    lines.push(
        "(the kinds overlap: a run contains its tool calls, a tool call its job, a job its \
         phases, a slice its proof; do not add them up)"
            .to_owned(),
    );
    let mut steps: Vec<&hotend_core::store::TimelineRow> = timeline.rows.iter().collect();
    steps.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms).then(a.seq.cmp(&b.seq)));
    lines.push(format!(
        "slowest steps ({} of {}):",
        slowest.min(steps.len()),
        steps.len()
    ));
    let rows: Vec<Vec<String>> = steps
        .into_iter()
        .take(slowest)
        .map(|row| {
            vec![
                seconds(row.duration_ms),
                row.kind.as_str().to_owned(),
                render::shorten(&render::clean(&row.name), 24),
                row.version.map_or("-".to_owned(), |v| v.to_string()),
                row.start_ms.map_or("-".to_owned(), seconds),
                if row.ok { "ok" } else { "failed" }.to_owned(),
                if row.auto { "auto" } else { "" }.to_owned(),
            ]
        })
        .collect();
    lines.extend(
        table::render(
            &[
                "took",
                "kind",
                "name",
                "version",
                "at (in run)",
                "outcome",
                "",
            ],
            &rows,
        )
        .lines()
        .map(str::to_owned),
    );
    lines
}

fn seconds(ms: u64) -> String {
    format!("{:.2} s", ms as f64 / 1000.0)
}

pub async fn prepare(args: PrepareArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let mut options = PrepareOptions::default();
    for text in &args.copies {
        let (part, copies) = pair::<u32>(text, "PART=COPIES, for example --copies lid=2")?;
        options.copies.insert(part, copies);
    }
    for text in &args.up {
        let (part, up) = pair::<String>(text, "PART=DIRECTION, for example --up lid=-z")?;
        options.orientations.insert(part, up);
    }
    let core = open(data_dir).await?;
    let project = app::find_project(&core, args.project.project.as_deref()).await?;
    let prepared = core.prepare_run(&project.id, args.version, options).await?;
    if args.json {
        print_json(&prepared)?;
    } else {
        println!(
            "version {} prepared for {} and {}: {} plate(s)",
            prepared.version,
            prepared.printer_id,
            render::clean(&prepared.material_id),
            prepared.plates.len()
        );
        for orientation in &prepared.orientations {
            println!(
                "- {} x{}: {}. {}",
                orientation.part,
                orientation.copies,
                render::clean(&orientation.turned),
                render::clean(&orientation.explanation)
            );
        }
        if let Some(clearance) = prepared.clearance_mm {
            println!(
                "laid out mid-bed with {clearance} mm of room round every piece for its brim, \
                 {} mm from the edge, clear of {} keep-out zone(s)",
                prepared.margin_mm.unwrap_or_default(),
                prepared.keepouts.len()
            );
        }
        for plate in &prepared.plates {
            let names: Vec<&str> = plate.items.iter().map(|item| item.name.as_str()).collect();
            println!("plate {}: {}", plate.index, names.join(", "));
            if let Some(file) = prepared.plate_file(plate.index) {
                println!("  {}", file.display());
            }
            if let Some(summary) = prepared.plans.iter().find(|p| p.plate == plate.index) {
                match &summary.blocked {
                    Some(blocked) => println!(
                        "  print settings: BLOCKED ({}): {}",
                        blocked.code,
                        render::clean(&blocked.sentence)
                    ),
                    None => println!("  print settings: {}", summary.settings_source),
                }
            }
        }
        if !prepared.plans.is_empty() {
            println!("`hotend plan explain` gives every print setting with its reason");
        }
        for piece in &prepared.unplaced {
            println!(
                "DID NOT FIT: {}: {}",
                piece.name,
                render::clean(&piece.reason)
            );
        }
        let mut checks = String::new();
        report::check_table(&mut checks, &prepared.checks);
        print!("{}", render::clean(&checks));
        for warning in &prepared.warnings {
            println!("warning: {}", render::clean(warning));
        }
    }
    if prepared.unplaced.is_empty() {
        Ok(())
    } else {
        Err(CliError::Reported)
    }
}

pub async fn gauge(args: GaugeArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let cards: Vec<CardRef> = args
        .cards
        .iter()
        .map(|text| {
            serde_json::from_str(text).map_err(|_| {
                CliError::setup(format!(
                    "`--card {text}` is not a card, for example --card '{{\"card\": \
                     \"peg_hole\", \"args\": {{\"diameter\": 6.0, \"length\": 6.0, \"fit\": \
                     \"slide\"}}}}'"
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    if !args.out.is_dir() {
        return Err(CliError::setup(format!(
            "the output folder {} does not exist; create it first",
            args.out.display()
        )));
    }
    let core = open(data_dir).await?;
    let (project, cards) = if cards.is_empty() {
        let project = app::find_project(&core, args.project.project.as_deref()).await?;
        (Some(project.id), None)
    } else {
        (None, Some(cards))
    };
    let export = core
        .gauge_export(project.as_deref(), None, cards, args.nozzle, &args.out)
        .await?;
    if args.json {
        return print_json(&export);
    }
    for gauge in &export.gauges {
        println!("gauge {} ({})", gauge.name, gauge.card);
        for dimension in &gauge.dimensions {
            println!(
                "  measure {}: {} drawn {:.3} mm - {}",
                dimension.object,
                dimension.feature,
                dimension.drawn,
                render::clean(&dimension.what)
            );
        }
    }
    for file in &export.files {
        println!("{}", file.path.display());
    }
    println!(
        "print the plate, measure with a caliper and record the readings with \
         `hotend calibrate --reading hole:<drawn>=<measured>`"
    );
    Ok(())
}

/// Parses `hole:6.49=6.31`.
fn reading(text: &str) -> Result<GaugeReading, CliError> {
    let parsed = text.split_once(':').and_then(|(feature, sizes)| {
        let feature = match feature.trim() {
            "hole" => GaugeFeature::Hole,
            "peg" => GaugeFeature::Peg,
            _ => return None,
        };
        let (drawn, measured) = sizes.split_once('=')?;
        Some(GaugeReading {
            feature,
            drawn: drawn.trim().parse().ok()?,
            measured: measured.trim().parse().ok()?,
        })
    });
    parsed.ok_or_else(|| {
        CliError::setup(format!(
            "`--reading {text}` is not FEATURE:DRAWN=MEASURED with hole or peg and sizes in \
             mm, for example --reading hole:6.49=6.31"
        ))
    })
}

pub async fn calibrate(args: CalibrateArgs, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let readings: Vec<GaugeReading> = args
        .readings
        .iter()
        .map(|text| reading(text))
        .collect::<Result<_, _>>()?;
    let core = open(data_dir).await?;
    if readings.is_empty() {
        let calibration = core.calibration_get().await?;
        if args.json {
            return print_json(&calibration);
        }
        match &calibration.table {
            Some(table) => println!(
                "calibration of {}:\n{}",
                calibration.printer_id,
                serde_json::to_string_pretty(table).unwrap_or_default()
            ),
            None => println!(
                "nothing is measured for {} yet: every clearance is a guessed default. \
                 Export a gauge with `hotend gauge`, print it and record what you measure",
                calibration.printer_id
            ),
        }
        return Ok(());
    }
    let update = core.calibration_record(readings, args.nozzle).await?;
    if args.json {
        return print_json(&update);
    }
    println!(
        "recorded for {} and {} at {}:",
        update.printer_id,
        render::clean(&update.material_id),
        update.measured_at
    );
    let changes: BTreeMap<&str, String> = update
        .changes
        .iter()
        .map(|change| {
            (
                change.quantity.as_str(),
                format!(
                    "{:.3} -> {:.3} mm (from {} reading(s), sigma {:.3})",
                    change.before, change.after, change.readings, change.sigma
                ),
            )
        })
        .collect();
    for (quantity, change) in changes {
        println!("- {quantity}: {change}");
    }
    println!("the next build of every project uses the new table");
    Ok(())
}

/// A refusal of the core during `settings set`, said with what it means for the settings.
fn not_changed(error: &hotend_core::CoreError) -> CliError {
    let message = format!(
        "{}; the settings were not changed",
        render::clean(&error.to_string())
    );
    match error {
        hotend_core::CoreError::InvalidInput(_) | hotend_core::CoreError::NotConfigured(_) => {
            CliError::setup(message)
        }
        _ => CliError::failed(message),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_timeline_shows_totals_per_kind_then_the_slowest_steps() {
        use hotend_core::store::{StepKind, Timeline, TimelineRow};
        let row = |seq: i64, kind: StepKind, name: &str, ms: u64| TimelineRow {
            seq,
            run_id: Some("r".into()),
            version: Some(1),
            kind,
            name: name.into(),
            auto: false,
            ok: true,
            start_ms: Some(0),
            duration_ms: ms,
            at_ms: 0,
        };
        let timeline = Timeline {
            project_id: "p".into(),
            rows: vec![
                row(1, StepKind::Tool, "measure", 40),
                row(2, StepKind::Job, "build", 4_000),
                row(3, StepKind::Tool, "write_model_code", 4_200),
                row(4, StepKind::Run, "run", 9_000),
            ],
            dropped: 2,
        };
        let lines = timeline_lines("Tray", &timeline, 2);
        assert_eq!(
            lines[0],
            "timeline of Tray: 4 step(s), 2 older step(s) dropped"
        );
        // The runs come before the totals: one run of 9 s, 4.24 s of it in tools.
        assert_eq!(lines[1], "runs: 1 (1 ended without an error)");
        assert_eq!(lines[2], "  run length: median 9.00 s, worst 9.00 s");
        assert_eq!(
            lines[3],
            "  model wait (run minus its tool steps): median 4.76 s, worst 4.76 s"
        );
        assert_eq!(lines[4], "totals per kind (longest first):");
        assert!(lines.iter().any(|line| line.contains("do not add them up")));
        let runs = timeline_runs(&timeline);
        assert_eq!(
            runs,
            [RunStat {
                run_id: "r".into(),
                ok: true,
                first_text_ms: None,
                duration_ms: 9_000,
                tools_ms: 4_240,
            }]
        );
        assert_eq!(median_and_worst(vec![1, 9, 4, 6]), Some((5, 9)));
        assert_eq!(median_and_worst(Vec::new()), None);
        let text = lines.join("\n");
        // Totals: the run first, then the tools (two steps), then the job.
        let run = text.find("run ").unwrap();
        let tool = text.find("tool ").unwrap();
        let job = text.find("job ").unwrap();
        assert!(run < tool && tool < job, "{text}");
        assert!(text.contains("slowest steps (2 of 4):"), "{text}");
        let slowest = &text[text.find("slowest steps").unwrap()..];
        assert!(
            slowest.find("9.00 s").unwrap() < slowest.find("4.20 s").unwrap(),
            "{text}"
        );
        assert!(!slowest.contains("measure"), "{text}");
        let totals = timeline_totals(&timeline);
        assert_eq!(totals[1]["kind"], "tool");
        assert_eq!(totals[1]["count"], 2);
        assert_eq!(totals[1]["total_ms"], 4_240);
    }

    #[test]
    fn readings_and_pairs_are_parsed_strictly() {
        let parsed = reading("hole:6.49=6.31").unwrap();
        assert_eq!(parsed.feature, GaugeFeature::Hole);
        assert_eq!((parsed.drawn, parsed.measured), (6.49, 6.31));
        for bad in ["slot:6=6", "hole:6", "hole:a=b", "6=6"] {
            assert!(reading(bad).is_err(), "{bad}");
        }
        assert_eq!(pair::<u32>("lid=2", "x").unwrap(), ("lid".to_owned(), 2));
        assert!(pair::<u32>("lid=two", "x").is_err());
        assert!(pair::<u32>("=2", "x").is_err());
    }
}
