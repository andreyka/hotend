//! `hotend printer`: a real printer's status, read over the local network.
//!
//! Guarantees:
//! - Reading is read-only: the core's listener cannot publish, so nothing typed here
//!   reaches the printer, and Developer Mode stays off.
//! - The printer's certificate is trusted only by a person at a terminal who was shown its
//!   fingerprint and subject and then typed `yes` (or, without that, through the person's
//!   own file of Bambu Lab's certificate authorities). Anything typed before the question
//!   is discarded; no flag or environment variable stands in for the answer.
//! - The access code is never taken from the command line and never printed: it is read
//!   from BAMBU_LAN_ACCESS_CODE by the core, or stored here from standard input or a prompt
//!   without echo.

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use clap::Subcommand;
use hotend_core::{
    Core, CoreEvent, LanPrinterStatus, MatchedBy, PrinterCertificate, PrinterLanSetup,
    SecretBackend,
};
use zeroize::Zeroizing;

use crate::error::CliError;
use crate::{SecretsOpt, app, render};

#[derive(Debug, Subcommand)]
pub enum PrinterCommand {
    /// Show the printer's status: phase, layers, progress, time left, temperatures,
    /// problems and job name. Read-only. The first time, the printer's certificate is shown
    /// and you are asked to confirm it.
    Status {
        /// Keep following the printer and print each report until Ctrl-C.
        #[arg(long)]
        watch: bool,
        /// Seconds to wait for a report (Hotend never asks the printer for one; it sends
        /// one when something changes).
        #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..=120))]
        wait: u64,
        #[arg(long, conflicts_with = "watch")]
        json: bool,
    },
    /// Store, remove or check the printer's LAN access code (write-only: it is never shown).
    #[command(subcommand)]
    AccessCode(AccessCodeCommand),
    /// Forget the confirmed printer certificate; the next `status` asks again.
    ForgetCertificate,
    /// List the printers that announce themselves on your network: opens UDP 2021 on all IPv4
    /// interfaces for the seconds asked (1 to 30) and only receives. Nothing is sent and
    /// nothing is stored. The entries are unverified claims: compare the address and serial
    /// with the printer's own network screen before you use one.
    Discover {
        /// Seconds to listen, 1 to 30.
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=30))]
        seconds: u64,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AccessCodeCommand {
    /// Store the access code shown on the printer's screen, read from standard input (a
    /// pipe) or typed at a prompt without echo; never from the command line.
    /// BAMBU_LAN_ACCESS_CODE in the environment takes precedence over a stored code.
    Set {
        #[command(flatten)]
        secrets: SecretsOpt,
        /// Anything after `set` is refused without being repeated: it may be the code.
        #[arg(hide = true, num_args = 0.., allow_hyphen_values = true)]
        rejected: Vec<String>,
    },
    /// Remove the stored access code.
    Delete {
        #[command(flatten)]
        secrets: SecretsOpt,
    },
    /// Say where the access code would come from (never the code).
    Status {
        #[command(flatten)]
        secrets: SecretsOpt,
    },
}

/// What every suggestion of `printer discover` is, said with the list and in its JSON.
pub const DISCOVER_NOTICE: &str = "These are claims anyone on the network can make: before you \
     use one, compare its address and serial with the printer's own network screen.";

/// Text from an announcement, for the terminal: control and format characters removed.
fn claimed(value: &Option<String>) -> String {
    value.as_deref().map_or_else(
        || "not announced".to_owned(),
        |text| render::clean(&hotend_core::printer_discovery::clean_untrusted_text(text)),
    )
}

/// What `printer discover` found, as lines for the terminal. Names and codes are the
/// printers' own claims, cleaned and shown as text only. What is said follows the counters:
/// a look cut short says so, datagrams that were not usable are counted, and the network hint
/// is given only when nothing arrived at all.
pub fn discover_lines(
    found: &hotend_core::printer_discovery::Discovered,
    seconds: u64,
) -> Vec<String> {
    let mut lines = Vec::new();
    for printer in &found.printers {
        let addresses = printer
            .addresses
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "serial {} at {addresses}: name {}, model {}, connection {}, bound {}",
            printer.serial.as_str(),
            claimed(&printer.name),
            claimed(&printer.model_code),
            claimed(&printer.connect_mode),
            claimed(&printer.bind_state),
        ));
        if let Some(warning) = &printer.warning {
            lines.push(format!("  warning: {}", render::clean(warning)));
        }
    }
    if found.printers.is_empty() {
        lines.push(if found.received == 0 {
            format!(
                "nothing arrived in {seconds} s. Look longer (--seconds up to 30), or take the \
                 address and serial from the printer's network screen: hotend settings set \
                 --printer-lan-ip <ip> --printer-serial <serial>. Under WSL, or behind a \
                 firewall, announcements may not reach this computer"
            )
        } else {
            format!(
                "{} datagram{} arrived in {seconds} s, none of them a usable announcement of a \
                 printer on this network",
                found.received,
                if found.received == 1 { "" } else { "s" }
            )
        });
    }
    if found.truncated {
        lines.push(
            "the look was cut short: it keeps a limited number of announcements, printers and \
             addresses, and more arrived than that"
                .to_owned(),
        );
    }
    if found.ended_early {
        lines.push(
            "the look ended early: the listening socket failed, so a printer may have been \
             missed: look again"
                .to_owned(),
        );
    }
    if found.noisy {
        lines.push(
            "the network was noisy during the look (datagrams were dropped or many could not \
             be used), so a printer may have been missed: look again"
                .to_owned(),
        );
    } else if found.drops_unknown {
        lines.push(
            "whether the system dropped datagrams during the look is not known, so a printer \
             may have been missed: look again if yours is not listed"
                .to_owned(),
        );
    }
    lines.push(format!(
        "{} datagram{} arrived, {} not used",
        found.received,
        if found.received == 1 { "" } else { "s" },
        found.dropped
    ));
    if !found.printers.is_empty() {
        lines.push(format!(
            "{DISCOVER_NOTICE} Nothing was stored; to use one: hotend settings set \
             --printer-lan-ip <ip> --printer-serial <serial>"
        ));
    }
    lines
}

/// What `printer discover --json` prints: the look, and a field that says what its entries
/// are.
pub fn discover_json(found: &hotend_core::printer_discovery::Discovered) -> serde_json::Value {
    let mut value = serde_json::to_value(found).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.insert("unverified".to_owned(), DISCOVER_NOTICE.into());
    }
    value
}

/// One line about the setup, for `settings show`.
pub fn setup_line(setup: &PrinterLanSetup) -> String {
    let Some(address) = &setup.address else {
        return "no printer address (`hotend settings set --printer-lan-ip <ip> \
                --printer-serial <serial>`)"
            .to_owned();
    };
    let trust = match setup.trust.as_str() {
        "ca_file" => "certificate checked against your Bambu Lab CA file".to_owned(),
        "pinned" => "certificate confirmed (pinned)".to_owned(),
        _ => "certificate not confirmed yet (`hotend printer status` asks)".to_owned(),
    };
    format!(
        "{} serial {}, read-only; {trust}; access code: {}",
        address.ip,
        address.serial,
        code_words(&setup.access_code)
    )
}

fn code_words(source: &str) -> &'static str {
    match source {
        "environment" => "from BAMBU_LAN_ACCESS_CODE",
        "secret_store" => "stored in the key store",
        "unreadable" => "the key store cannot be read",
        _ => "not set (BAMBU_LAN_ACCESS_CODE, or `hotend printer access-code set`)",
    }
}

fn temperature(current: Option<f64>, target: Option<f64>) -> String {
    match (current, target) {
        (Some(current), Some(target)) if target > 0.0 => format!("{current:.0}/{target:.0} °C"),
        (Some(current), _) => format!("{current:.0} °C"),
        _ => "not reported yet".to_owned(),
    }
}

/// The status as lines for the terminal. Text from the printer is cleaned first.
pub fn status_lines(status: &LanPrinterStatus) -> Vec<String> {
    let state = &status.state;
    let mut lines = Vec::new();
    if status.reports == 0 {
        lines.push(
            "no report yet: the printer sends one when something changes (Hotend never asks \
             for one)"
                .to_owned(),
        );
    }
    lines.push(format!(
        "phase:     {}: {}",
        state.phase,
        render::clean(&state.headline)
    ));
    let job = state
        .job_name
        .as_deref()
        .map_or_else(|| "none reported".to_owned(), render::clean);
    lines.push(match (&status.job_id, &status.matched_name) {
        (Some(id), Some(name)) if status.matched_by.is_some_and(MatchedBy::by_name) => {
            let form = if status.matched_by == Some(MatchedBy::ShortName) {
                "it was given, reported without the file's hash and without the eight hex \
                 digits of its label"
            } else {
                "it was given, without the file's full hash"
            };
            format!(
                "job:       {job} (the Hotend job {id} handed off to Bambu Connect, matched only \
                 by the name `{}` {form}: the print may not be the checked file)",
                render::clean(name)
            )
        }
        (Some(id), Some(name)) => format!(
            "job:       {job} (the Hotend job {id} handed off to Bambu Connect, matched by the \
             name `{}`)",
            render::clean(name)
        ),
        _ => format!("job:       {job} (printer status; not matched to a Hotend job)"),
    });
    let mut progress = Vec::new();
    if let Some(percent) = state.progress_percent {
        progress.push(format!("{percent}%"));
    }
    match (state.layer, state.total_layers) {
        (Some(layer), Some(total)) => progress.push(format!("layer {layer} of {total}")),
        (Some(layer), None) => progress.push(format!("layer {layer}")),
        _ => {}
    }
    if let Some(minutes) = state.remaining_minutes {
        progress.push(format!("{minutes} min left"));
    }
    lines.push(format!(
        "progress:  {}",
        if progress.is_empty() {
            "not reported yet".to_owned()
        } else {
            progress.join(", ")
        }
    ));
    let nozzles: Vec<String> = status
        .nozzles
        .iter()
        .map(|n| format!("#{} {}", n.id, temperature(n.current_c, n.target_c)))
        .collect();
    lines.push(format!(
        "nozzles:   {}",
        if nozzles.is_empty() {
            "not reported yet".to_owned()
        } else {
            nozzles.join(", ")
        }
    ));
    lines.push(format!(
        "bed:       {}; chamber: {}",
        temperature(status.bed.current_c, status.bed.target_c),
        temperature(status.chamber.current_c, status.chamber.target_c)
    ));
    if state.problems.is_empty() {
        lines.push("problems:  none reported".to_owned());
    } else {
        lines.push("problems:".to_owned());
        for problem in &state.problems {
            lines.push(format!(
                "  - {} [{}]{}{}",
                render::clean(&problem.message),
                render::clean(&problem.raw_code),
                problem
                    .meaning
                    .as_deref()
                    .map(|m| format!(": {}", render::clean(m)))
                    .unwrap_or_default(),
                if problem.blocking { " (blocking)" } else { "" }
            ));
        }
    }
    if let Some(ended) = &status.ended {
        lines.push(format!(
            "offline:   the connection ended: {} (not reopened)",
            render::clean(ended)
        ));
    }
    lines
}

/// Asks the person at the terminal; true only for `yes` typed after the question.
fn ask_yes(question: &str) -> Result<bool, CliError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(CliError::setup(
            "the printer's certificate is confirmed by a person at a terminal who has seen \
             it, and this is not a terminal: nothing was stored and nothing was connected to. \
             Run `hotend printer status` in a terminal",
        ));
    }
    std::io::stdout().flush()?;
    crate::print::discard_typed_ahead().map_err(|error| {
        CliError::setup(format!(
            "what was typed before the question could not be discarded ({error}); nothing \
             was stored"
        ))
    })?;
    print!("{question} Type `yes` to trust it, anything else to stop: ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "yes")
}

fn certificate_text(certificate: &PrinterCertificate) -> String {
    let fingerprint = certificate
        .sha256
        .as_bytes()
        .chunks(8)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "The printer at {} (serial {}) presents this certificate:\n  \
         SHA-256: {fingerprint}\n  subject: {}\n  issuer:  {}\n\n{}\n",
        certificate.ip,
        certificate.serial,
        render::clean(&certificate.subject),
        render::clean(&certificate.issuer),
        certificate.note
    )
}

/// The first look, the question and the pin.
async fn confirm_certificate(core: &Core) -> Result<(), CliError> {
    println!("Taking a first look at the printer's certificate (nothing is sent to it)...");
    let certificate = core.printer_certificate_probe().await?;
    println!("{}", certificate_text(&certificate));
    if !ask_yes("Trust this certificate for reading the printer's status?")? {
        return Err(CliError::setup(
            "the certificate was not confirmed: nothing was stored and the printer's status \
             was not read",
        ));
    }
    core.printer_certificate_confirm(&certificate.sha256)
        .await?;
    println!("Confirmed. Later connections must present this same certificate.\n");
    Ok(())
}

async fn status(core: &Core, watch: bool, wait: u64, json: bool) -> Result<(), CliError> {
    let setup = core.printer_lan_get().await?;
    let Some(address) = setup.address.clone() else {
        return Err(CliError::setup(
            "no printer address is set: `hotend settings set --printer-lan-ip <ip> \
             --printer-serial <serial>` (the serial is on the printer's screen)",
        ));
    };
    // Without an access code there is nothing to sign in with: nothing is looked at yet.
    if !matches!(setup.access_code.as_str(), "environment" | "secret_store") {
        return Err(CliError::setup(format!(
            "the printer's LAN access code: {}; nothing was connected to",
            code_words(&setup.access_code)
        )));
    }
    if setup.trust == "unconfirmed" {
        confirm_certificate(core).await?;
    }
    if !watch {
        let status = core.printer_status_read(Duration::from_secs(wait)).await?;
        if json {
            let text = serde_json::to_string_pretty(&status)
                .map_err(|error| CliError::failed(error.to_string()))?;
            println!("{text}");
            return Ok(());
        }
        println!(
            "printer {} (serial {}), read-only, {} report(s):",
            address.ip, address.serial, status.reports
        );
        for line in status_lines(&status) {
            println!("{line}");
        }
        return Ok(());
    }
    let mut events = core.events();
    core.printer_watch_start().await?;
    println!(
        "following the printer {} (serial {}), read-only; Ctrl-C to stop",
        address.ip, address.serial
    );
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                core.printer_watch_stop().await;
                println!("stopped");
                return Ok(());
            }
            event = events.recv() => match event {
                Ok(CoreEvent::Printer { status }) => {
                    println!("--- report {}", status.reports);
                    for line in status_lines(&status) {
                        println!("{line}");
                    }
                    if status.ended.is_some() {
                        // One session here: the window is the one that tries again.
                        core.printer_watch_stop().await;
                        return Err(CliError::failed("the printer status connection ended"));
                    }
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}

/// The most standard input may hold: the code is at most 32 characters.
const MAX_CODE_INPUT: u64 = 256;

/// Reads the code from standard input: the first line of a pipe, or a prompt without echo.
/// Every buffer that held the text is wiped when it is dropped; the piped input is read
/// into a buffer large enough that it is never reallocated (which would leave a copy).
fn read_code() -> Result<Zeroizing<String>, CliError> {
    let raw = if std::io::stdin().is_terminal() {
        Zeroizing::new(
            rpassword::prompt_password("Printer LAN access code (typing is hidden, then Enter): ")
                .map_err(|error| CliError::setup(format!("cannot read the code: {error}")))?,
        )
    } else {
        let mut text = Zeroizing::new(String::with_capacity(2 * MAX_CODE_INPUT as usize));
        std::io::stdin()
            .take(MAX_CODE_INPUT)
            .read_to_string(&mut text)
            .map_err(|_| CliError::setup("cannot read the code from standard input"))?;
        text
    };
    first_line_code(&raw).ok_or_else(|| CliError::setup("no code was given; nothing was stored"))
}

/// The first line of `raw`, trimmed, in a buffer that is wiped on drop; `None` if empty.
fn first_line_code(raw: &str) -> Option<Zeroizing<String>> {
    let code = raw.lines().next().unwrap_or("").trim();
    (!code.is_empty()).then(|| Zeroizing::new(code.to_owned()))
}

async fn access_code(
    command: AccessCodeCommand,
    data_dir: Option<PathBuf>,
) -> Result<(), CliError> {
    match command {
        AccessCodeCommand::Set { secrets, rejected } => {
            if !rejected.is_empty() {
                return Err(CliError::setup(
                    "`hotend printer access-code set` takes nothing after `set`. A code is \
                     never read from the command line (it would stay in your shell history): \
                     run the command and type the code at the prompt, or pipe it in",
                ));
            }
            let backend = app::secret_backend(secrets.secrets);
            if matches!(backend, SecretBackend::Environment) {
                return Err(CliError::setup(
                    "with `--secrets env` Hotend only reads secrets: set \
                     BAMBU_LAN_ACCESS_CODE in its environment instead (keep it in a file of \
                     your own with mode 600 and load it in your shell before starting \
                     Hotend), or use `--secrets file` \
                     (HOTEND_SECRETS=file) to store it in a file of your own",
                ));
            }
            let core = app::open_core(data_dir, backend).await?;
            let mut code = read_code()?;
            // The text moves into the core's secret, which wipes it; the empty buffer left
            // here is wiped too.
            core.printer_lan_key_set(std::mem::take(&mut *code)).await?;
            println!("stored the printer's access code in the key store");
        }
        AccessCodeCommand::Delete { secrets } => {
            let core = app::open_core(data_dir, app::secret_backend(secrets.secrets)).await?;
            core.printer_lan_key_delete().await?;
            println!("removed the stored access code");
        }
        AccessCodeCommand::Status { secrets } => {
            let core = app::open_core(data_dir, app::secret_backend(secrets.secrets)).await?;
            let source = core.printer_lan_key_status().await?;
            println!("access code: {}", code_words(&source));
        }
    }
    Ok(())
}

pub async fn run(command: PrinterCommand, data_dir: Option<PathBuf>) -> Result<(), CliError> {
    match command {
        PrinterCommand::Status { watch, wait, json } => {
            let core = app::open_core(data_dir, SecretBackend::from_env()).await?;
            status(&core, watch, wait, json).await
        }
        PrinterCommand::AccessCode(command) => access_code(command, data_dir).await,
        PrinterCommand::Discover { seconds, json } => {
            let core = app::open_core(data_dir, SecretBackend::from_env()).await?;
            let found = core.printer_discover(Duration::from_secs(seconds)).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&discover_json(&found))
                        .map_err(|e| CliError::failed(e.to_string()))?
                );
            } else {
                for line in discover_lines(&found, seconds) {
                    println!("{line}");
                }
            }
            Ok(())
        }
        PrinterCommand::ForgetCertificate => {
            let core = app::open_core(data_dir, SecretBackend::from_env()).await?;
            core.printer_certificate_forget().await?;
            println!(
                "forgot the printer's certificate; the next `hotend printer status` asks again"
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotend_core::{NozzleReading, PrinterProblem, PrinterState, TemperatureReading};

    #[allow(clippy::unwrap_used)]
    fn suggestion(
        serial: &str,
        addresses: &[&str],
        warning: Option<&str>,
    ) -> hotend_core::printer_discovery::Suggestion {
        hotend_core::printer_discovery::Suggestion {
            serial: hotend_core::printer_discovery::Serial::new(serial).unwrap(),
            addresses: addresses.iter().map(|a| a.parse().unwrap()).collect(),
            model_code: Some("N6".into()),
            name: Some("Work\u{1b}[31m\u{202E}shop\u{200B}".into()),
            connect_mode: Some("lan".into()),
            bind_state: None,
            warning: warning.map(str::to_owned),
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn discovered_printers_are_shown_as_cleaned_text_with_the_advice_and_warnings() {
        use hotend_core::printer_discovery::Discovered;

        let found = Discovered {
            printers: vec![suggestion(
                "20P0AB123456789",
                &["192.168.1.50", "192.168.1.66"],
                Some("announced from more than one address"),
            )],
            received: 3,
            dropped: 1,
            truncated: false,
            noisy: false,
            drops_unknown: false,
            ended_early: false,
        };
        let lines = discover_lines(&found, 5);
        assert!(lines[0].starts_with("serial 20P0AB123456789 at 192.168.1.50, 192.168.1.66:"));
        // Control and format characters do not reach the terminal.
        assert!(lines[0].contains("name Work[31mshop,"), "{lines:?}");
        assert!(lines[0].contains("bound not announced"), "{lines:?}");
        assert_eq!(lines[1], "  warning: announced from more than one address");
        assert_eq!(lines[2], "3 datagrams arrived, 1 not used");
        let advice = lines.last().unwrap();
        assert!(advice.starts_with(DISCOVER_NOTICE));
        assert!(advice.contains("Nothing was stored; to use one:"));
        assert_eq!(lines.len(), 4);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_discover_wording_follows_the_counters() {
        use hotend_core::printer_discovery::Discovered;

        // Nothing arrived: the network hint, and no "to use one".
        let none = discover_lines(&Discovered::default(), 5);
        assert!(
            none[0].starts_with("nothing arrived in 5 s. Look longer"),
            "{none:?}"
        );
        assert!(
            none[0].contains("hotend settings set --printer-lan-ip"),
            "{none:?}"
        );
        assert!(!none[0].contains("every few seconds"), "{none:?}");
        assert!(none[0].contains("Under WSL, or behind a firewall"));
        assert!(
            !none.iter().any(|line| line.contains("to use one")),
            "{none:?}"
        );
        // Datagrams arrived, none usable: counted, without the network hint.
        let junk = Discovered {
            received: 7,
            dropped: 7,
            ..Discovered::default()
        };
        let lines = discover_lines(&junk, 5);
        assert_eq!(
            lines[0],
            "7 datagrams arrived in 5 s, none of them a usable announcement of a printer on this network"
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("WSL") || line.contains("to use one"))
        );
        // Cut short: said, with the printers it kept.
        let cut = Discovered {
            printers: vec![suggestion("20P0AB123456789", &["192.168.1.50"], None)],
            received: 600,
            dropped: 599,
            truncated: true,
            noisy: true,
            drops_unknown: false,
            ended_early: false,
        };
        let lines = discover_lines(&cut, 5);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("the look was cut short")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("a printer may have been missed")),
            "{lines:?}"
        );
        // A drop count that could not be read is not a quiet look: said as unknown.
        let unknown = Discovered {
            printers: vec![suggestion("20P0AB123456789", &["192.168.1.50"], None)],
            received: 1,
            drops_unknown: true,
            ..Discovered::default()
        };
        let lines = discover_lines(&unknown, 5);
        assert!(
            lines.iter().any(|line| line
                .starts_with("whether the system dropped datagrams during the look is not known")),
            "{lines:?}"
        );
        let early = Discovered {
            ended_early: true,
            ..Discovered::default()
        };
        assert!(
            discover_lines(&early, 5)
                .iter()
                .any(|line| line.starts_with("the look ended early: the listening socket failed")),
        );
        assert_eq!(discover_json(&early)["ended_early"], true);
        let known = Discovered {
            drops_unknown: false,
            ..unknown
        };
        assert!(
            !discover_lines(&known, 5)
                .iter()
                .any(|line| line.contains("may have been missed")),
        );
        // JSON: the same look, and a field that says the entries are unverified claims, cleaned.
        let json = discover_json(&cut);
        assert_eq!(json["unverified"], DISCOVER_NOTICE);
        assert_eq!(json["truncated"], true);
        assert_eq!(json["received"], 600);
        assert_eq!(json["printers"][0]["serial"], "20P0AB123456789");
    }

    #[test]
    fn the_code_is_the_first_line_trimmed_in_a_wiped_buffer() {
        let code: Option<Zeroizing<String>> = first_line_code("  abc123XY \nsecond line\n");
        assert_eq!(code.as_deref().map(String::as_str), Some("abc123XY"));
        assert!(first_line_code("").is_none());
        assert!(first_line_code("   \nabc123XY").is_none());
    }

    fn status(job_id: Option<&str>) -> LanPrinterStatus {
        LanPrinterStatus {
            state: PrinterState {
                phase: "printing".into(),
                headline: "Printing \u{1b}[31mlayer 10".into(),
                progress_percent: Some(40),
                remaining_minutes: Some(25),
                layer: Some(10),
                total_layers: Some(50),
                job_name: Some("box-v3".into()),
                bed_c: Some(55.0),
                problems: vec![PrinterProblem {
                    message: "The nozzle is clogged".into(),
                    raw_code: "HMS_0300_0100_0001_0007".into(),
                    meaning: None,
                    blocking: true,
                    help_url: None,
                }],
                ams: Vec::new(),
            },
            nozzles: vec![NozzleReading {
                id: 0,
                current_c: Some(219.6),
                target_c: Some(220.0),
            }],
            bed: TemperatureReading {
                current_c: Some(55.0),
                target_c: Some(55.0),
            },
            chamber: TemperatureReading::default(),
            reports: 3,
            job_id: job_id.map(str::to_owned),
            matched_name: job_id.map(|_| "box-v3".to_owned()),
            matched_by: job_id.map(|_| MatchedBy::File),
            connected: true,
            ended: None,
            outside_holders: Vec::new(),
            received_at_ms: None,
            spools: Vec::new(),
            left_out: Vec::new(),
            printer_id: String::new(),
            spools_whole: false,
        }
    }

    #[test]
    fn the_status_says_whether_it_is_a_hotend_job_and_cleans_printer_text() {
        let ours = status_lines(&status(Some("0192-job"))).join("\n");
        assert!(
            ours.contains("the Hotend job 0192-job handed off to Bambu Connect"),
            "{ours}"
        );
        assert!(ours.contains("40%, layer 10 of 50, 25 min left"), "{ours}");
        assert!(ours.contains("#0 220/220 °C"), "{ours}");
        assert!(ours.contains("HMS_0300_0100_0001_0007") && ours.contains("(blocking)"));
        assert!(!ours.contains('\u{1b}'));
        let other = status_lines(&status(None)).join("\n");
        assert!(
            other.contains("printer status; not matched to a Hotend job"),
            "{other}"
        );
        assert!(other.contains("chamber: not reported yet"), "{other}");
    }

    #[test]
    fn a_job_matched_by_its_name_alone_says_the_print_may_not_be_the_checked_file() {
        let by_file = status_lines(&status(Some("0192-job"))).join("\n");
        assert!(
            !by_file.contains("may not be the checked file"),
            "{by_file}"
        );
        let mut named = status(Some("0192-job"));
        named.matched_by = Some(MatchedBy::Name);
        named.matched_name = Some("box-v3-\u{1b}[2J0a1b2c3d".into());
        let lines = status_lines(&named).join("\n");
        assert!(
            lines.contains("matched only by the name `box-v3-")
                && lines.contains(
                    "0a1b2c3d` it was given, without the file's full hash: the print may not \
                     be the checked file"
                ),
            "{lines}"
        );
        assert!(!lines.contains('\u{1b}'));
        named.matched_by = Some(MatchedBy::ShortName);
        let lines = status_lines(&named).join("\n");
        assert!(
            lines.contains("without the eight hex digits of its label")
                && lines.contains("the print may not be the checked file"),
            "{lines}"
        );
    }
}
