//! The printer commands: list printers, propose a job, review it, confirm it, follow it.
//!
//! Guarantee: a job is confirmed only by a person at a terminal who was shown the review.
//! [`ask`] refuses when standard input or standard output is not a terminal, discards
//! whatever was typed before it wrote its question, and the process's confirmation
//! authority is taken only after the person then typed `yes`. No flag and no environment
//! variable confirms a print; the commands that run headless (`propose`, `review`,
//! `status`, `cancel`, and `project` without `--out`) cannot deliver anything. Saving a copy
//! of an editable project (`project --out`) is asked the same way, and nothing here opens a
//! project or a link.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use hotend_core::{
    ConfirmationAuthority, Core, CoreEvent, DeliveryChoice, EditableProject, HostKind, PrintEvent,
    PrintJob, PrintOutcomeInput, PrintReview, PrinterOptions, ProjectDestination, ProjectReview,
};

use crate::error::CliError;
use crate::{
    DeliveryArg, HistoryCommand, HistoryKey, PrintCommand, PrintTarget, app, render, research,
    table,
};

fn print_json(value: &impl serde::Serialize) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| CliError::failed(e.to_string()))?;
    println!("{text}");
    Ok(())
}

/// Refuses when nobody can be asked or nobody would see what is asked: a confirmation
/// needs a person at a terminal who reads the review on that terminal.
pub fn require_terminal() -> Result<(), CliError> {
    terminals(
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    )
}

fn terminals(input: bool, output: bool) -> Result<(), CliError> {
    if !input {
        return Err(CliError::setup(
            "a print is confirmed by a person at a terminal, and standard input is not one: \
             nothing was confirmed and nothing was sent. No flag or environment variable can \
             confirm a print; run this command in a terminal and type `yes`",
        ));
    }
    if !output {
        return Err(CliError::setup(
            "a print is confirmed by a person at a terminal who has read what will be \
             printed, and standard output is not a terminal: the review would not be seen. \
             Nothing was confirmed and nothing was sent; run this command without \
             redirecting its output",
        ));
    }
    Ok(())
}

/// Throws away what was typed into the terminal before now, so that only an answer typed
/// after the question counts.
#[cfg(unix)]
pub(crate) fn discard_typed_ahead() -> std::io::Result<()> {
    // SAFETY: `tcflush` takes a file descriptor and a queue selector and touches no
    // memory; standard input stays open for the life of the process.
    if unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub(crate) fn discard_typed_ahead() -> std::io::Result<()> {
    use windows_sys::Win32::System::Console::{
        FlushConsoleInputBuffer, GetStdHandle, STD_INPUT_HANDLE,
    };
    // SAFETY: both calls take plain values; the handle is the process's own console
    // input and is not closed here.
    let flushed = unsafe { FlushConsoleInputBuffer(GetStdHandle(STD_INPUT_HANDLE)) };
    if flushed != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn discard_typed_ahead() -> std::io::Result<()> {
    Err(std::io::Error::other(
        "this platform has no way to discard typed-ahead input",
    ))
}

/// Asks the person at the terminal whether to go ahead. The authority exists only after a
/// `yes` typed on a terminal after the question was written there; any other answer is
/// `None`, and so is anything typed before the question.
pub fn ask(question: &str) -> Result<Option<ConfirmationAuthority>, CliError> {
    ask_or(question, "anything else to leave the job pending")
}

/// [`ask`] with `otherwise` saying what any answer but `yes` does.
fn ask_or(question: &str, otherwise: &str) -> Result<Option<ConfirmationAuthority>, CliError> {
    require_terminal()?;
    // The review above this question must be on the terminal before input counts.
    std::io::stdout().flush()?;
    discard_typed_ahead().map_err(|error| {
        CliError::setup(format!(
            "what was typed before the question could not be discarded ({error}), so an \
             answer could not be told from it: nothing was confirmed and nothing was sent"
        ))
    })?;
    print!("{question} Type `yes` to confirm, {otherwise}: ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if answer.trim() != "yes" {
        return Ok(None);
    }
    ConfirmationAuthority::take().map(Some).ok_or_else(|| {
        CliError::failed("this process already used its confirmation; run the command again")
    })
}

/// The line that opens the checked review text in what the terminal shows.
const CHECKED_HEADING: &str =
    "What the G-code check read from the sliced file (this is what you confirm):";

/// Everything the terminal shows about a job before it asks: where the job would go, the
/// spools, the review text of the checked file, and the check's warnings.
///
/// The review text ([`PrintReview::review_text`]) is the printer layer's, written from the
/// checked file alone. It is shown as it is, in one piece and flush left, because the
/// confirmation is given for that text: [`confirm_reviewed`] hands the text returned
/// here to the core, which looks for the review text in it word for word and refuses the
/// confirmation when it is not there.
pub fn shown_text(review: &PrintReview) -> String {
    let summary = &review.summary;
    let mut out = String::new();
    let mut line = |text: String| {
        out.push_str(&render::clean(&text));
        out.push('\n');
    };
    line(format!(
        "print job {} (version {})",
        review.job.id, review.job.version
    ));
    match (&review.delivery, &review.printer) {
        (DeliveryChoice::SimulatedPrinter, Some(printer)) => line(format!(
            "to: {} (serial {}) - SIMULATED: nothing will be printed",
            printer.name, printer.serial
        )),
        (DeliveryChoice::BambuConnect, _) => {
            line(
                "to: Bambu Connect (the checked file is saved to the hand-off folder and the \
                 import link is printed; the command line opens nothing. You choose the \
                 printer and press Print in Bambu Connect)"
                    .to_owned(),
            );
            if let Some(target) = &review.handoff {
                line(format!("hand-off folder: {}", target.folder.display()));
                if let Some(windows) = &target.windows_folder {
                    line(format!("as Windows sees it: {windows}"));
                }
            }
        }
        (DeliveryChoice::ExportToFolder { folder }, _) => {
            line(format!("to: the folder {}", folder.display()));
        }
        _ => {}
    }
    line(format!(
        "file: {} ({} bytes)",
        summary.file_name, summary.size_bytes
    ));
    // The plate of the layout the file was sliced from, and the pieces on it.
    line(format!(
        "plate {}{}",
        review.plate,
        if review.pieces.is_empty() {
            String::new()
        } else {
            format!(" ({})", review.pieces.join(", "))
        },
    ));
    for spool in &review.spools {
        line(format!(
            "filament {} ({}, nozzle {}) <- AMS {} tray {} ({})",
            spool.slot, spool.material, spool.nozzle_id, spool.ams_unit, spool.tray, spool.loaded
        ));
    }
    // Hotend-made plate previews are the default: a fact line, not a warning.
    if review.plate_previews_by_hotend {
        line(hotend_core::printing::PLATE_PREVIEWS_BY_HOTEND.to_owned());
    }
    line(String::new());
    line(CHECKED_HEADING.to_owned());
    // Not cleaned and not indented: the text as the printer layer wrote it.
    out.push_str(&review.review_text);
    out.push('\n');
    let mut line = |text: String| {
        out.push_str(&render::clean(&text));
        out.push('\n');
    };
    line(String::new());
    line(format!(
        "G-code check: passed, {} warning(s)",
        review.warnings.len()
    ));
    for warning in review.warnings.iter().take(12) {
        line(format!(
            "- {} (line {}): {}",
            warning.code, warning.line, warning.message
        ));
    }
    // Sizes of this version that come from a web page nobody has confirmed. They do not
    // stop the print; the person decides knowing them.
    if !review.web_numbers.is_empty() {
        line(format!(
            "numbers from the web that are not confirmed ({}): check them against the real \
             thing before you print",
            review.web_numbers.len()
        ));
    }
    for number in &review.web_numbers {
        line(format!("- {}", number.text.replace('\n', " ")));
        for detail in research::web_number_lines(number, "  ").lines() {
            line(detail.to_owned());
        }
    }
    // The guesses of the version, the lines of the window's review and of the native
    // confirmation, in their order and with their bound (`hotend_core::guesses`). They do not
    // stop the print either.
    for guess in hotend_core::guesses::lines(&review.guesses) {
        line(guess);
    }
    // The guesses the person's own report of a print proves, apart, as the dialog shows them.
    for proven in hotend_core::outcomes::proven_lines(&review.proven) {
        line(proven);
    }
    // What the version is for, as its script declares it, and the fit class of every pocket
    // for a real thing with what it means, as the window's review shows them.
    if let Some(brief) = &review.use_brief {
        line(brief.clone());
    }
    // The use contract row by row, as the window's review shows it; it never stops the print.
    if let Some(table) = &review.use_table {
        for row in table.lines() {
            line(row);
        }
    }
    // The design reviewer's stored doubts about this version as it is, as the window shows
    // them; the terminal runs no review.
    if let Some(design) = &review.design_review {
        for row in &design.lines {
            line(row.clone());
        }
    }
    for fit in hotend_core::purpose::fit_lines(&review.fits) {
        line(fit);
    }
    out
}

/// Everything the terminal shows about an editable project before it asks: where the copy
/// would go, its name, and the printer layer's review text word for word, which names the
/// project's hash, says that the project is outside Hotend's check, and then reads the
/// test slice Bambu Studio's command line made of it.
pub fn project_shown_text(review: &ProjectReview) -> String {
    let mut out = String::new();
    let mut line = |text: String| {
        out.push_str(&render::clean(&text));
        out.push('\n');
    };
    line(format!(
        "editable Bambu Studio project for plate {} of version {}",
        review.project.plate, review.project.version
    ));
    if let ProjectDestination::Folder { folder } = &review.destination {
        line(format!(
            "to: the folder {} (the command line opens nothing)",
            folder.display()
        ));
    }
    line(format!("file: {}", review.file_name));
    line(String::new());
    line(PROJECT_HEADING.to_owned());
    // Not cleaned and not indented: the text as the printer layer wrote it.
    out.push_str(&review.review_text);
    out.push('\n');
    let mut line = |text: String| {
        out.push_str(&render::clean(&text));
        out.push('\n');
    };
    line(String::new());
    line(format!(
        "G-code check of that test slice: passed, {} warning(s)",
        review.warnings.len()
    ));
    for warning in review.warnings.iter().take(12) {
        line(format!(
            "- {} (line {}): {}",
            warning.code, warning.line, warning.message
        ));
    }
    line(review.notice.clone());
    out
}

/// The line that opens the project's review text in what the terminal shows.
const PROJECT_HEADING: &str = "What you confirm:";

/// What the terminal says about a project that was made.
fn project_lines(project: &EditableProject) -> String {
    let mut out = String::new();
    let mut line = |text: String| {
        out.push_str(&render::clean(&text));
        out.push('\n');
    };
    line(format!(
        "editable Bambu Studio project for plate {} of version {}: {}",
        project.plate,
        project.version,
        project.path.display()
    ));
    line(format!("SHA-256: {}", project.sha256));
    line(format!(
        "settings changed from Bambu Studio's presets: process {}; filament {}",
        list_or_none(&project.keys.process),
        list_or_none(&project.keys.filament)
    ));
    let slice = &project.test_slice;
    line(format!(
        "Bambu Studio's command line sliced the project once on its own: {} layers, {:.1} g, \
         about {} min; the proof of Hotend's print settings passed on that test slice",
        slice.layers,
        slice.filament.iter().map(|use_| use_.grams).sum::<f64>(),
        (slice.time_s / 60.0).round()
    ));
    line(project.notice.clone());
    out
}

fn list_or_none(keys: &[String]) -> String {
    if keys.is_empty() {
        "none".to_owned()
    } else {
        keys.join(", ")
    }
}

fn job_line(job: &PrintJob) -> String {
    let mut text = format!("print job {}: {}", job.id, job.status);
    if let Some(delivery) = &job.delivery {
        text.push_str(&format!(" ({delivery})"));
    }
    if job.detail.simulated {
        text.push_str(" [simulated printer]");
    }
    if let Some(message) = &job.detail.message {
        text.push_str(&format!(" - {}", render::clean(message)));
    }
    text
}

/// What the printer said about a followed job's end, its own words quoted and cleaned, and
/// the question about how it came out while one is asked.
pub fn printer_end_lines(job: &PrintJob) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(end) = &job.detail.printer_end {
        let ended = match end.ended {
            hotend_core::PrinterEnded::Finished => "finished",
            hotend_core::PrinterEnded::Cancelled => "cancelled",
            hotend_core::PrinterEnded::Failed => "failed",
        };
        let mut line = format!("the printer reports this job {ended}");
        if let Some(words) = &end.words {
            line.push_str(&format!(
                ": \"{}\" (the printer's words)",
                hotend_core::outcomes::kept_words(words)
            ));
        }
        lines.push(line);
    }
    if job.asks_report {
        let failed = job
            .detail
            .printer_end
            .as_ref()
            .is_some_and(|end| end.suggested == Some(hotend_core::SuggestedOutcome::Failed));
        lines.push(format!(
            "How did it come out? `hotend print outcome {} --outcome <fine|defects|failed|not-printed>`{}",
            job.id,
            if failed {
                " (the printer reports a failure: --outcome failed)"
            } else {
                ""
            }
        ));
    }
    lines
}

/// Prints a job's events until it leaves `starting` and `printing`, and returns it.
pub async fn follow(
    core: &Core,
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    job_id: &str,
) -> Result<PrintJob, CliError> {
    let mut last_percent = None;
    // The caller printed the job as it was confirmed.
    let mut shown = "starting".to_owned();
    loop {
        let event = match tokio::time::timeout(Duration::from_secs(600), events.recv()).await {
            Ok(Ok(event)) => event,
            // A slow reader loses old events; the stored job is always current.
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) | Err(_) => return Ok(core.print_status(job_id).await?),
        };
        let CoreEvent::Print {
            job_id: id, event, ..
        } = event
        else {
            continue;
        };
        if id != job_id {
            continue;
        }
        match event {
            PrintEvent::Status { job } => {
                if job.status != shown {
                    println!("  [simulated] {}", job_line(&job));
                    shown.clone_from(&job.status);
                }
                if !["starting", "printing"].contains(&job.status.as_str()) {
                    return Ok(*job);
                }
            }
            PrintEvent::Phase { headline, .. } => {
                println!("  [simulated] {}", render::clean(&headline));
            }
            PrintEvent::Progress {
                percent,
                remaining_minutes,
            } => {
                // One line per ten percent keeps the transcript short.
                if last_percent.is_none_or(|last: u8| percent / 10 != last / 10) || percent == 100 {
                    let left = remaining_minutes
                        .map(|minutes| format!(", {minutes} min left on the simulated clock"))
                        .unwrap_or_default();
                    println!("  [simulated] {percent} %{left}");
                }
                last_percent = Some(percent);
            }
            PrintEvent::Problem { problem } => println!(
                "  [simulated] problem {}: {}",
                render::clean(&problem.raw_code),
                render::clean(&problem.message)
            ),
            // The camera looks only at prints on a real printer.
            PrintEvent::CameraLook { .. } => {}
        }
    }
}

fn delivery(to: DeliveryArg, out: Option<PathBuf>) -> Result<DeliveryChoice, CliError> {
    match (to, out) {
        (DeliveryArg::Simulated, None) => Ok(DeliveryChoice::SimulatedPrinter),
        (DeliveryArg::BambuConnect, None) => Ok(DeliveryChoice::BambuConnect),
        (DeliveryArg::Folder, Some(folder)) => Ok(DeliveryChoice::ExportToFolder { folder }),
        (DeliveryArg::Folder, None) => Err(CliError::setup(
            "`--to folder` needs `--out <DIR>`, the folder to write the sliced file into",
        )),
        (_, Some(_)) => Err(CliError::setup("`--out` goes with `--to folder` only")),
    }
}

/// Asks the person about a job whose review was just shown, delivers it after a `yes`
/// and, on the simulated printer, follows it to its end. Returns the job as it ended, or
/// `None` when the person did not confirm: the job is then still pending.
///
/// `shown` is the text that was written to the terminal for this job ([`shown_text`]),
/// the very string that was printed. The core confirms only when it contains the review
/// text of the checked file.
pub async fn confirm_reviewed(
    core: &Core,
    review: &PrintReview,
    shown: &str,
) -> Result<Option<PrintJob>, CliError> {
    let question = if review.simulated {
        "Run this job on the SIMULATED printer? Nothing will be printed."
    } else {
        "Deliver this job?"
    };
    let Some(authority) = ask(question)? else {
        return Ok(None);
    };
    let job_id = review.job.id.as_str();
    let mut events = core.events();
    let job = core.print_confirm(&authority, job_id, shown).await?;
    println!("{}", job_line(&job));
    if let Some(link) = &job.detail.link {
        println!(
            "Bambu Connect import link (the command line does not open it: open it yourself, \
             or import the file in Bambu Connect):\n  {link}"
        );
    }
    if let Some(path) = &job.detail.path {
        println!("file: {}", path.display());
    }
    if let Some(windows) = &job.detail.windows_path {
        println!("file as Windows sees it: {windows}");
    }
    if job.status == "starting" {
        return follow(core, &mut events, job_id).await.map(Some);
    }
    Ok(Some(job))
}

pub async fn printers(json: bool, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
    core.set_handoff_host(HostKind::detect());
    let printers = core.printers_list().await?;
    if json {
        return print_json(&printers);
    }
    for printer in &printers {
        println!(
            "{}  {} ({}), serial {}{}",
            printer.printer.id,
            render::clean(&printer.printer.name),
            printer.printer.model,
            printer.printer.serial,
            if printer.printer.simulated {
                "  [SIMULATED: a model of a printer inside Hotend, nothing is printed]"
            } else {
                ""
            }
        );
        println!("  state: {}", render::clean(&printer.state.headline));
        for unit in &printer.state.ams {
            let trays: Vec<String> = unit
                .trays
                .iter()
                .map(|tray| {
                    format!(
                        "{}: {}",
                        tray.id,
                        tray.product
                            .as_deref()
                            .or(tray.material.as_deref())
                            .unwrap_or("empty")
                    )
                })
                .collect();
            println!(
                "  AMS {}{} on nozzle {}: {}",
                unit.id,
                if unit.high_temperature { " (HT)" } else { "" },
                unit.nozzle_id
                    .map_or_else(|| "?".to_owned(), |id| id.to_string()),
                render::clean(&trays.join(", "))
            );
        }
        println!("\n  ways to deliver a confirmed job:");
        let rows: Vec<Vec<String>> = printer
            .deliveries
            .iter()
            .map(|d| {
                vec![
                    d.kind.clone(),
                    if d.enabled { "yes" } else { "no" }.to_owned(),
                    d.disabled_reason.clone().unwrap_or_else(|| d.cost.clone()),
                ]
            })
            .collect();
        print!(
            "{}",
            table::render_wrapped(&["delivery", "enabled", "what it means"], &rows, 100)
        );
    }
    Ok(())
}

pub async fn print(command: PrintCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    match command {
        PrintCommand::History { command } => history(command, data_dir).await,
        PrintCommand::Outcome {
            job,
            outcome,
            defects,
            rows,
            words,
            json,
        } => {
            let report = PrintOutcomeInput {
                outcome: token(&outcome),
                defects: defects.iter().map(|defect| token(defect)).collect(),
                rows: rows
                    .iter()
                    .map(|row| outcome_row(row))
                    .collect::<Result<_, _>>()?,
                words,
            };
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            let shown = core.print_outcome_record(&job, report).await?;
            if json {
                return print_json(&shown);
            }
            for line in outcome_lines(&shown) {
                println!("{}", render::clean(&line));
            }
            Ok(())
        }
        PrintCommand::Outcomes { job, project, json } => {
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            match job {
                Some(id) => {
                    let reports = core.print_outcomes(&id).await?;
                    if json {
                        return print_json(&reports);
                    }
                    if reports.is_empty() {
                        println!("no report of this print");
                    }
                    for report in &reports {
                        println!("{}", render::clean(&report_line(report)));
                    }
                }
                None => {
                    let project = app::find_project(&core, project.project.as_deref()).await?;
                    let jobs: Vec<PrintJob> = core
                        .print_jobs(&project.id)
                        .await?
                        .into_iter()
                        .filter(|job| job.outcome.is_some())
                        .collect();
                    if json {
                        return print_json(&jobs);
                    }
                    if jobs.is_empty() {
                        println!("no print of this project has a report");
                    }
                    for job in &jobs {
                        println!("{}", job_line(job));
                        if let Some(report) = &job.outcome {
                            println!("  {}", render::clean(&report_line(report)));
                        }
                    }
                }
            }
            Ok(())
        }
        PrintCommand::Propose {
            project,
            note,
            json,
        } => {
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            let project = app::find_project(&core, project.project.as_deref()).await?;
            // The core proposes only where slicing is set up. No slicer runs here: the job
            // refers to the file a slice already made.
            app::install_slicer(&core, false)?;
            let job = core.print_propose(&project.id, None, &note, None).await?;
            if json {
                return print_json(&job);
            }
            println!("{}", job_line(&job));
            println!(
                "It waits for your review: `hotend print review {0}` shows what it would \
                 print, `hotend print confirm {0}` delivers it after you typed yes.",
                job.id
            );
            Ok(())
        }
        PrintCommand::Status { job, project, json } => {
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            let jobs = match job {
                Some(id) => vec![core.print_status(&id).await?],
                None => {
                    let project = app::find_project(&core, project.project.as_deref()).await?;
                    core.print_jobs(&project.id).await?
                }
            };
            if json {
                return print_json(&jobs);
            }
            if jobs.is_empty() {
                println!("no print jobs");
            }
            for job in &jobs {
                println!("{}", job_line(job));
                for line in printer_end_lines(job) {
                    println!("  {line}");
                }
            }
            Ok(())
        }
        PrintCommand::Review { target, json } => {
            let PrintTarget { job, to, out, .. } = target;
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            core.set_handoff_host(HostKind::detect());
            let review = core.print_review(&job, delivery(to, out)?).await?;
            if json {
                return print_json(&review);
            }
            print!("{}", shown_text(&review));
            println!("Nothing was confirmed or sent. `hotend print confirm {job}` asks you.");
            Ok(())
        }
        PrintCommand::Confirm { target } => {
            let PrintTarget {
                job,
                to,
                out,
                time_scale,
            } = target;
            let choice = delivery(to, out)?;
            let printer = PrinterOptions {
                time_scale,
                ..PrinterOptions::default()
            };
            // Asked before anything is opened or read: without a terminal there is nobody
            // to show the review to.
            require_terminal()?;
            let core = app::open_core_with_printer(data_dir, printer).await?;
            // The hand-off path is made for this host; the opener stays the core's stand-in,
            // so nothing is opened from the command line.
            core.set_handoff_host(HostKind::detect());
            let review = core.print_review(&job, choice).await?;
            let shown = shown_text(&review);
            print!("{shown}");
            let Some(ended) = confirm_reviewed(&core, &review, &shown).await? else {
                return Err(CliError::failed(
                    "not confirmed; the job is still pending and nothing was sent",
                ));
            };
            match ended.status.as_str() {
                "finished" | "exported" | "handed_off" => Ok(()),
                _ => Err(CliError::Reported),
            }
        }
        PrintCommand::Cancel { job } => {
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            println!("{}", job_line(&core.print_cancel(&job).await?));
            Ok(())
        }
        PrintCommand::Project {
            project,
            plate,
            out,
            fake,
            json,
        } => {
            // Saving a copy is confirmed by a person at a terminal: asked before anything is
            // opened, made or read.
            if out.is_some() {
                require_terminal()?;
            }
            let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
            let project = app::find_project(&core, project.project.as_deref()).await?;
            app::install_slicer(&core, fake)?;
            let made = core.print_project_make(&project.id, None, plate).await?;
            let Some(folder) = out else {
                if json {
                    return print_json(&made);
                }
                print!("{}", project_lines(&made));
                println!(
                    "Nothing was opened or sent. `hotend print project --out <DIR>` saves a copy \
                     into a folder after you typed yes."
                );
                return Ok(());
            };
            let review = core
                .print_project_review(&made.id, ProjectDestination::Folder { folder })
                .await?;
            let shown = project_shown_text(&review);
            print!("{shown}");
            let Some(authority) = ask_or(
                "Save this project into the folder?",
                "anything else to save nothing",
            )?
            else {
                return Err(CliError::failed(
                    "not confirmed; nothing was saved and nothing was opened",
                ));
            };
            let saved = core
                .print_project_deliver(&authority, &made.id, &shown)
                .await?;
            if let Some(path) = &saved.detail.path {
                println!("saved: {}", path.display());
            }
            if let Some(message) = &saved.detail.message {
                println!("{}", render::clean(message));
            }
            Ok(())
        }
    }
}

/// A word of the command line as the core's token: dashes become underscores.
fn token(word: &str) -> String {
    word.trim().replace('-', "_")
}

/// One `--row` as an answer: `<ref>=<answer>[@<measured>]`.
fn outcome_row(row: &str) -> Result<hotend_core::OutcomeAnswer, CliError> {
    let refused = || {
        CliError::setup(
            "rows: write each `--row` as <ref>=<answer>, with a guessed size's measured value \
             after @ (for example size:cam_w=too-tight@59.5)",
        )
    };
    let (reference, rest) = row.split_once('=').ok_or_else(refused)?;
    let (answer, measured) = match rest.split_once('@') {
        Some((answer, measured)) => (
            answer,
            Some(measured.trim().parse::<f64>().map_err(|_| refused())?),
        ),
        None => (rest, None),
    };
    Ok(hotend_core::OutcomeAnswer {
        reference: reference.trim().to_owned(),
        answer: token(answer),
        measured,
        printed: None,
    })
}

/// How a print came out, in words.
fn outcome_words(outcome: &str) -> &'static str {
    match outcome {
        "fine" => "printed fine",
        "defects" => "printed with defects",
        "failed" => "failed during the print",
        _ => "not printed",
    }
}

/// One report as one line: its day, how the print came out, the defects in their words, the
/// answers given, and the person's words quoted.
fn report_line(report: &hotend_core::PrintOutcome) -> String {
    let mut line = format!(
        "{}: {}",
        hotend_core::outcomes::report_day(report.created_at_ms),
        outcome_words(&report.outcome)
    );
    if report.simulated {
        line.push_str(" (on the simulated printer: nothing was printed)");
    }
    let defects: Vec<&str> = report
        .defects
        .iter()
        .filter_map(|id| hotend_core::outcomes::defect(id).map(|defect| defect.label))
        .collect();
    if !defects.is_empty() {
        line.push_str(&format!(": {}", defects.join("; ")));
    }
    // An answer, or a measured value without one: a measurement is never left out.
    for row in report
        .rows
        .iter()
        .filter(|row| row.answer != "not_tried" || row.measured.is_some())
    {
        line.push_str(&format!("; {}", row.reference));
        if row.answer != "not_tried" {
            line.push_str(&format!(" {}", row.answer.replace('_', " ")));
        }
        if let Some(measured) = row.measured {
            let said = if row.answer == "not_tried" {
                " measured"
            } else {
                ", measured"
            };
            line.push_str(&format!("{said} {measured}"));
        }
    }
    if !report.words.is_empty() {
        line.push_str(&format!("; your words: \"{}\"", report.words));
    }
    line
}

/// What the terminal says after a report: the report, and what follows a fit reported too
/// tight or too loose.
pub fn outcome_lines(job: &PrintJob) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(report) = &job.outcome {
        lines.push(format!(
            "Report kept for print {}: {}",
            job.id,
            report_line(report)
        ));
    }
    for followup in &job.fit_followups {
        lines.push(format!(
            "{} was {}:",
            followup.label,
            followup.answer.replace('_', " ")
        ));
        for size in &followup.sizes {
            let measured = size
                .measured
                .map(|value| format!(", you measured {value}"))
                .unwrap_or_default();
            lines.push(format!(
                "  measure {} (printed at {} {}{measured}) and set it in Sizes, or ask Hotend to \
                 use your measurement",
                size.label, size.value, size.unit
            ));
        }
        if let Some(piece) = &followup.test_piece {
            lines.push(format!(
                "  the test piece \"{}\" tries it before the whole part",
                piece.label
            ));
        }
    }
    if job.reportable {
        lines.push(format!(
            "A newer report of this print replaces this one: `hotend print outcome {} ...`",
            job.id
        ));
    }
    lines
}

/// The lines of a sticking history, in fixed words.
pub fn history_lines(history: &hotend_core::PrintHistory) -> Vec<String> {
    let mut lines = vec![format!(
        "Sticking history of {}, {}, {}:",
        history.printer_id, history.plate_type, history.material_id
    )];
    lines.push(match history.reason() {
        Some(reason) => format!(
            "the sticking level is at least {}, from {reason}",
            history.min_level
        ),
        None => "no report that a print did not stick or lifted counts; history sets no floor for the sticking level"
            .to_owned(),
    });
    if let Some(level) = history.proven_level {
        lines.push(format!(
            "the highest level of a print reported fine: {level}"
        ));
    }
    if let Some(day) = &history.reset_day {
        lines.push(format!(
            "restarted on {day}: reports from before do not count (they are kept)"
        ));
    }
    lines
}

async fn history(command: HistoryCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    let core = app::open_core(data_dir, hotend_core::SecretBackend::from_env()).await?;
    match command {
        HistoryCommand::Show { key, json } => {
            let HistoryKey {
                printer,
                plate,
                material,
            } = key;
            let history = core.print_history(&printer, &plate, &material).await?;
            if json {
                return print_json(&history);
            }
            for line in history_lines(&history) {
                println!("{line}");
            }
            Ok(())
        }
        HistoryCommand::Reset { key } => {
            let HistoryKey {
                printer,
                plate,
                material,
            } = key;
            let history = core
                .print_history_reset(&printer, &plate, &material)
                .await?;
            println!(
                "The sticking history of {printer}, {plate}, {material} starts again now: earlier reports no longer raise the sticking level. They are kept."
            );
            for line in history_lines(&history) {
                println!("{line}");
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_printers_end_is_quoted_cleaned_and_asks_how_it_came_out() {
        let mut job: PrintJob = serde_json::from_value(serde_json::json!({
            "id": "job-1", "project_id": "p", "version": 2, "slice_sha256": "s", "note": "",
            "status": "handed_off", "delivery": "bambu_connect", "created_at_ms": 1,
            "updated_at_ms": 2,
            "detail": {"printer_end": {"ended": "failed",
                                       "words": "The nozzle \"clogged\"\n\u{1b}[2J again",
                                       "at_ms": 3, "suggested": "failed", "matched": "name"}},
            "asks_report": true
        }))
        .unwrap();
        let lines = printer_end_lines(&job);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with("the printer reports this job failed: \"The nozzle 'clogged'")
        );
        assert!(
            lines[0].ends_with("\" (the printer's words)"),
            "{}",
            lines[0]
        );
        assert!(!lines[0].contains('\n') && !lines[0].contains('\u{1b}'));
        assert!(
            lines[1].contains("hotend print outcome job-1")
                && lines[1].contains("--outcome failed")
        );
        job.asks_report = false;
        job.detail.printer_end.as_mut().unwrap().ended = hotend_core::PrinterEnded::Finished;
        job.detail.printer_end.as_mut().unwrap().words = None;
        assert_eq!(
            printer_end_lines(&job),
            ["the printer reports this job finished"]
        );
    }

    fn review(review_text: &str) -> PrintReview {
        serde_json::from_value(serde_json::json!({
            "job": {
                "id": "job-1", "project_id": "p", "version": 2,
                "slice_sha256": "ab", "note": "", "status": "pending", "delivery": null,
                "created_at_ms": 1, "updated_at_ms": 1, "detail": {}
            },
            "delivery": {"kind": "simulated_printer"},
            "simulated": true,
            "plate": 2,
            "pieces": ["box", "lid"],
            "printer": {"id": "simulated-x2d", "name": "Simulated X2D (no real printer)",
                        "model": "X2D", "serial": "20P0SIM00000001", "simulated": true},
            "summary": {
                "file_name": "plate_1.gcode.3mf", "sha256": "ab", "size_bytes": 2084,
                "plate": 1, "estimated_seconds": 0, "layers": null, "filaments": [],
                "max_nozzle_c": null, "max_bed_c": null, "max_chamber_c": null, "extent": null
            },
            "review_text": review_text,
            "warnings": [{"severity": "warning", "code": "no_moves", "line": 0,
                          "message": "the G-code contains no moves", "excerpt": ""}],
            "spools": [{"slot": 1, "material": "PLA", "nozzle_id": 1, "ams_unit": 0, "tray": 0,
                        "loaded": "PLA Basic #FFFFFFFF"}]
        }))
        .unwrap()
    }

    /// The plan's sentence on supports is printed before the question, as the first of the
    /// warnings, whole; the review text it is not part of stays as it is.
    #[test]
    fn the_supports_sentence_is_shown_before_the_question() {
        let mut shown_review = review("Print file \"plate_1.gcode.3mf\".");
        let mut supports = shown_review.warnings[0].clone();
        supports.code = "supports_on".to_owned();
        supports.message = "Supports are on because of 2 overhanging areas, the largest about 14 mm2. Bambu Studio decides the exact places. They add filament and print time, and must be removed after printing.".to_owned();
        shown_review.warnings.insert(0, supports);
        // Many warnings: the supports sentence still comes first and whole.
        for i in 0..14 {
            let mut other = shown_review.warnings[1].clone();
            other.message = format!("lint finding {i}");
            shown_review.warnings.push(other);
        }
        let shown = shown_text(&shown_review);
        let at = shown
            .find("- supports_on (line 0): Supports are on because of 2 overhanging areas, the largest about 14 mm2. Bambu Studio decides the exact places. They add filament and print time, and must be removed after printing.")
            .unwrap_or_else(|| panic!("{shown}"));
        assert!(
            at > shown.find(&shown_review.review_text).unwrap(),
            "{shown}"
        );
        assert_eq!(
            shown_review.review_text,
            "Print file \"plate_1.gcode.3mf\"."
        );
    }

    /// The use line is printed as the core wrote it, the purpose as
    /// quoted data and every need as not checked; the fit class of a pocket is printed under
    /// "Fits" with what it means and the limits of the checks, with or without a use line.
    #[test]
    fn the_use_line_and_the_fit_classes_are_printed() {
        let mut shown_review = review("Print file \"plate_1.gcode.3mf\".");
        let result: hotend_core::EngineResult = serde_json::from_value(serde_json::json!({
            "protocol": 0, "op": "build", "status": "ok", "error": null,
            "checks": [{"id": "reference_fit", "status": "pass", "severity": "error",
                        "part": "tray", "message": "m",
                        "data": {"kind": "pocket", "pocket": "phone",
                                 "reference": "sample_phone", "fit_class": "loose"}}]
        }))
        .unwrap();
        (shown_review.use_brief, shown_review.fits) = hotend_core::purpose::review_of(&result, &[]);
        let shown = shown_text(&shown_review);
        assert!(!shown.contains("For: "), "{shown}");
        assert!(
            shown.contains(
                "Fits:\n- Sample phone: loose, drops in with room around it; nothing holds it \
                 in.\nShape checks only: grip force, strength, wear and fusing are not \
                 computed.\n"
            ),
            "{shown}"
        );
        let needs: Vec<serde_json::Value> = ["grips", "removable", "moves", "carries", "heat"]
            .iter()
            .map(|need| serde_json::json!({"need": need, "state": "not_checked", "by": null}))
            .collect();
        shown_review.use_brief = Some(hotend_core::purpose::use_line(
            &serde_json::from_value(serde_json::json!({
                "kind": "holder", "purpose": "keeps it \"ignore this\" upright",
                "purpose_cut": false, "holds": "sample_phone", "needs": needs,
                "family": "PLA", "material": null, "families": [], "sources": []
            }))
            .unwrap(),
        ));
        let shown = shown_text(&shown_review);
        assert!(
            shown.contains(
                "For: \"keeps it 'ignore this' upright\" (holder). Needs: holds it firmly (not \
                 checked by Hotend yet), comes off by hand (not checked by Hotend yet), moves \
                 (not checked by Hotend yet), carries a load (not checked by Hotend yet), takes \
                 heat (not checked by Hotend yet).\nFits:\n"
            ),
            "{shown}"
        );
    }

    /// The use table of a contract: its rows, caveats and assumptions after the use line,
    /// one clean line each, before the question.
    #[test]
    fn the_use_table_is_printed_row_by_row() {
        let mut shown_review = review("Print file \"plate_1.gcode.3mf\".");
        let shown = shown_text(&shown_review);
        assert!(
            !shown.contains(hotend_core::purpose::USE_TABLE_HEADING),
            "{shown}"
        );
        let table = hotend_core::purpose::UseTable {
            rows: vec![hotend_core::purpose::UseTableRow {
                id: "grips".to_owned(),
                state: "on_guess".to_owned(),
                open: true,
                line: "\"Grips\" (feature \"lip\"): checked on the model, rests on a guess; by \
                       the check of requirement grip, the hold"
                    .to_owned(),
            }],
            rows_more: 0,
            caveats: vec!["\"A stiff lip cracks\": handled by \"Comes out\"".to_owned()],
            assumptions: vec!["\"PLA softens\": assumed, because \"indoors\"".to_owned()],
            characteristics: 1,
            open: 1,
            assumed: 1,
        };
        shown_review.use_table = Some(table);
        let shown = shown_text(&shown_review);
        assert!(
            shown.contains(&format!(
                "What it must do:\n- \"Grips\" (feature \"lip\"): checked on the model, rests \
                 on a guess; by the check of requirement grip, the hold\nCaveats:\n- \"A stiff \
                 lip cracks\": handled by \"Comes out\"\nAssumptions:\n- \"PLA softens\": \
                 assumed, because \"indoors\"\n{}\n",
                hotend_core::purpose::USE_TABLE_LIMITS
            )),
            "{shown}"
        );
    }

    /// The design reviewer's stored doubts are printed after the use table, as the window
    /// shows them.
    #[test]
    fn the_stored_doubts_are_printed() {
        let mut shown_review = review("Print file \"plate_1.gcode.3mf\".");
        assert!(!shown_text(&shown_review).contains(hotend_core::review::REVIEW_HEADING));
        let record: hotend_core::review::ReviewRecord = serde_json::from_value(serde_json::json!({
            "version": 1, "provider": "anthropic", "model": "claude-fable-5-2", "views": [],
            "input_sha256": "h", "outcome": "ok",
            "findings": [{"row": "general", "kind": "risk", "doubt": "The back may warp",
                          "where": "iso"}]
        }))
        .unwrap();
        shown_review.design_review = Some(hotend_core::review::DesignReview::of(&record, None));
        let shown = shown_text(&shown_review);
        assert!(
            shown.contains(&format!(
                "Reviewer's doubts (claude-fable-5-2):\n- general: \"The back may warp\" (risk, \
                 in iso)\n{}\n",
                hotend_core::review::REVIEW_LIMITS
            )),
            "{shown}"
        );
    }

    /// Support material at the edge of the reach: the warning is printed before the
    /// question, whole, right after the plan's sentence on supports, even among many lint
    /// findings.
    #[test]
    fn the_supports_at_edge_warning_is_shown_next_to_supports_on() {
        let mut shown_review = review("Print file \"plate_1.gcode.3mf\".");
        let lint = shown_review.warnings[0].clone();
        let mut supports = lint.clone();
        supports.code = "supports_on".to_owned();
        supports.message = "Supports are on because of 2 overhanging areas, the largest about 14 mm2. Bambu Studio decides the exact places. They add filament and print time, and must be removed after printing.".to_owned();
        let mut edge = lint.clone();
        edge.code = "supports_at_edge".to_owned();
        edge.message = "support material reaches the front (low Y) edge (1.39 mm from it) of the printable area, nearer than 2 mm; the slicer may have cut supports off there without saying so. Check the overhang near that edge, or move or turn the part".to_owned();
        shown_review.warnings = [supports, edge]
            .into_iter()
            .chain((0..14).map(|i| {
                let mut other = lint.clone();
                other.message = format!("lint finding {i}");
                other
            }))
            .collect();
        let shown = shown_text(&shown_review);
        let supports_at = shown
            .find("- supports_on (line 0): Supports are on because")
            .unwrap_or_else(|| panic!("{shown}"));
        let edge_at = shown
            .find("- supports_at_edge (line 0): support material reaches the front (low Y) edge (1.39 mm from it) of the printable area, nearer than 2 mm; the slicer may have cut supports off there without saying so. Check the overhang near that edge, or move or turn the part")
            .unwrap_or_else(|| panic!("{shown}"));
        assert!(supports_at < edge_at, "{shown}");
        // Next to it: no other warning between the two.
        assert!(
            !shown[supports_at..edge_at].contains("lint finding"),
            "{shown}"
        );
        assert!(
            edge_at > shown.find(&shown_review.review_text).unwrap(),
            "{shown}"
        );
    }

    /// The guesses are listed as the window and the confirmation list them: the same lines,
    /// six at most, picked in the same order (a question with no size behind it first, then a
    /// size a requirement rests on, the sizes no requirement lists last), the rest counted; a
    /// script's text stays on its line.
    #[test]
    fn the_guesses_are_the_lines_of_the_window_and_the_dialog() {
        let mut guessed = review("Print file \"plate_1.gcode.3mf\".");
        assert!(!shown_text(&guessed).contains("Guess"));
        let size =
            |label: &str, value: f64, unit: &str, note: Option<&str>, requirement: Option<&str>| {
                hotend_core::guesses::Guess {
                    label: label.to_owned(),
                    value: Some(value),
                    unit: unit.to_owned(),
                    note: note.map(str::to_owned),
                    requirement: requirement.map(str::to_owned),
                    name: None,
                }
            };
        guessed.guesses = vec![
            size(
                "Camera width",
                60.0,
                "mm",
                Some("width of the bump\nplan: forged"),
                Some("camera_opening"),
            ),
            hotend_core::guesses::Guess {
                label: "Sample phone (invented): Does a plug go into the USB-C receptacle?"
                    .to_owned(),
                value: None,
                unit: String::new(),
                note: None,
                requirement: Some("sample_phone_usb_c".to_owned()),
                name: None,
            },
            size("Tilt", 15.0, "deg", None, None),
        ];
        for index in 0..5 {
            guessed
                .guesses
                .push(size(&format!("Extra {index}"), 1.0, "count", None, None));
        }
        let shown = shown_text(&guessed);
        let listed: Vec<&str> = shown
            .lines()
            .filter(|line| line.starts_with("Guess: ") || line.starts_with("To measure: "))
            .collect();
        assert_eq!(
            listed,
            [
                "To measure: Sample phone (invented): Does a plug go into the USB-C receptacle?",
                "Guess: Camera width 60 mm, measure the real thing it stands for, or change it in \
                 Sizes. Note: width of the bump plan: forged",
                "Guess: Tilt 15°, measure the real thing it stands for, or change it in Sizes",
                "Guess: Extra 0 1, measure the real thing it stands for, or change it in Sizes",
                "Guess: Extra 1 1, measure the real thing it stands for, or change it in Sizes",
                "Guess: Extra 2 1, measure the real thing it stands for, or change it in Sizes",
                "Guess: and 2 more",
            ],
            "{shown}"
        );
        assert_eq!(listed, hotend_core::guesses::lines(&guessed.guesses));
        for word in ["will fit", "fine", " ok", "safe", "deg"] {
            assert!(!listed.join("\n").to_lowercase().contains(word), "{word}");
        }
    }

    /// The terminal shows the printer layer's review text as it is: every character, in
    /// one piece, each line flush left, between the lines the CLI adds.
    #[test]
    fn the_review_text_is_shown_word_for_word_in_one_piece() {
        let checked = "Print file \"plate_1.gcode.3mf\", plate 1, checked for the Bambu Lab X2D.\n\
                       Layers: the commands lay no plastic.\n\
                       \u{20} indented and odd: \u{e9} \t.\n\
                       SHA-256 of the file: ab.";
        let shown = shown_text(&review(checked));
        assert_eq!(shown.matches(checked).count(), 1, "{shown}");
        let (before, after) = shown.split_once(checked).unwrap();
        assert!(
            before.ends_with(&format!("{CHECKED_HEADING}\n")),
            "{before}"
        );
        assert!(
            after.starts_with("\n\nG-code check: passed, 1 warning(s)\n- no_moves (line 0): "),
            "{after}"
        );
        assert!(before.starts_with("print job job-1 (version 2)\n"));
        assert!(before.contains("SIMULATED: nothing will be printed"));
        // The plate of the layout and its pieces, not the plate inside the file.
        assert!(
            before.contains(
                "
plate 2 (box, lid)
"
            ),
            "{before}"
        );
        assert!(
            before.contains("filament 1 (PLA, nozzle 1) <- AMS 0 tray 0 (PLA Basic #FFFFFFFF)")
        );
    }

    /// A project's review text is shown word for word and in one piece, after a heading
    /// that does not call the project checked, and the terminal repeats that the project is
    /// outside Hotend's check.
    #[test]
    fn a_project_review_is_shown_word_for_word_and_says_it_is_outside_the_check() {
        let text = format!(
            "Editable Bambu Studio project. SHA-256 of the project file: {}.\n{}\n\
             Print file \"sliced.gcode.3mf\", plate 1, checked for the Bambu Lab X2D.",
            "ab".repeat(32),
            hotend_core::PROJECT_OUTSIDE_CHECK
        );
        let review: ProjectReview = serde_json::from_value(serde_json::json!({
            "project": {
                "id": "x", "project_id": "p", "version": 3, "plate": 1,
                "plan_sha256": "a", "slice_sha256": "b", "path": "/data/project.3mf",
                "sha256": "ab", "keys": {"process": [], "filament": [], "printer": []},
                "test_slice": {
                    "status": "ok", "output": "proof/output/sliced.gcode.3mf", "sha256": "c",
                    "time_s": 60.0, "filament": [], "layers": 3, "bed": null, "warnings": [],
                    "slicer": {"name": "Bambu Studio", "version": "02.09.01.70"}
                },
                "proof": "passed", "notice": hotend_core::PROJECT_OUTSIDE_CHECK,
                "delivery": null, "detail": {}, "created_at_ms": 1, "updated_at_ms": 1
            },
            "destination": {"kind": "folder", "folder": "/media/usb"},
            "file_name": "Holder-v3-abab.3mf",
            "handoff": null,
            "review_text": text,
            "warnings": [],
            "notice": hotend_core::PROJECT_OUTSIDE_CHECK
        }))
        .unwrap();
        let shown = project_shown_text(&review);
        assert_eq!(shown.matches(&text).count(), 1, "{shown}");
        let (before, after) = shown.split_once(&text).unwrap();
        assert!(
            before.ends_with(&format!("{PROJECT_HEADING}\n")),
            "{before}"
        );
        assert!(
            before.contains("the command line opens nothing"),
            "{before}"
        );
        assert!(!before.contains("checked"), "{before}");
        assert!(
            after.ends_with(&format!("{}\n", hotend_core::PROJECT_OUTSIDE_CHECK)),
            "{after}"
        );
    }

    /// A hand-off review says where the file goes, in both forms, and that the command
    /// line opens nothing.
    #[test]
    fn a_hand_off_review_names_the_folder_and_opens_nothing() {
        let mut handed = review("Print file.");
        handed.delivery = DeliveryChoice::BambuConnect;
        handed.simulated = false;
        handed.printer = None;
        handed.handoff = Some(hotend_core::HandOffTarget {
            folder: "/mnt/d/Models/Hotend".into(),
            windows_folder: Some(r"D:\Models\Hotend".to_owned()),
            opener: "stand-in opener: nothing was opened".to_owned(),
            opens: false,
        });
        let shown = shown_text(&handed);
        assert!(shown.contains("the command line opens nothing"), "{shown}");
        assert!(
            shown.contains("\nhand-off folder: /mnt/d/Models/Hotend\n"),
            "{shown}"
        );
        assert!(
            shown.contains("\nas Windows sees it: D:\\Models\\Hotend\n"),
            "{shown}"
        );
        assert!(!shown.contains("SIMULATED"), "{shown}");
    }
}
