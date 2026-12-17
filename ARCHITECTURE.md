# Hotend architecture

Hotend turns a described part into a checked CAD model and then into a print job. This
document shows the components, who is allowed to do what, and the path a request takes from a
sentence to a print. The exact contracts between components are in `docs/PROTOCOL.md`; the
reasons behind the design are in `docs/DESIGN.md`.

## The idea in one paragraph

A language model is good at writing parametric CAD code and bad at being trusted. So Hotend
lets the model write code and nothing else. The code runs in a sandbox. Deterministic checks,
not the model, decide whether the result is a valid part that fits the printer. A vendor
slicer, also sandboxed, produces the print file, which is checked again. A person confirms
the print in a dialog the model cannot reach. Every step is carried out by one Rust core
that holds the secrets and the authority.

## Components

```mermaid
flowchart TB
    WINDOW["Window (web view, React)<br/>can set a key, never read one<br/>cannot confirm a print"]

    subgraph authority["The authority"]
        CORE["Rust core<br/>store · tool gateway · egress filter<br/>keys · print jobs · audit log"]
        DIALOG["Native print confirmation"]
    end

    subgraph sandboxed["Sandboxed child processes: no network, writes only to the job folder"]
        AGENT["Agent<br/>python -m hotend_agent"]
        ENGINE["CAD engine worker<br/>python -m hotend_engine.worker<br/>build123d on OCCT"]
        SLICER["Vendor slicer<br/>Bambu Studio or PrusaSlicer"]
    end

    subgraph outside["Outside"]
        LLM["Model provider<br/>your key"]
        SEARCH["Search service<br/>Keenable or Tavily"]
        CONNECT["Bambu Connect<br/>or a folder"]
        PRINTER["Printer on your network"]
    end

    WINDOW <-->|typed commands| CORE
    CORE --- DIALOG
    CORE <-->|JSON-RPC over stdio| AGENT
    CORE -->|one job, one fresh process| ENGINE
    CORE -->|one job| SLICER
    CORE -->|allow-listed host and paths, key added by the core| LLM
    CORE -->|one host per service, capped| SEARCH
    CORE -->|confirmed, checked file| CONNECT
    PRINTER -->|status reports, subscribe only| CORE
```

| Component | Where | What it does | Limits by design |
| --- | --- | --- | --- |
| Window | `apps/desktop/src` | Shows projects, the conversation, the 3D view, sliders, checks, plate, print review, settings | Can set a key but never read one. Cannot confirm a print. A release window has no network; a debug window loads its interface from the development server |
| Desktop shell | `apps/desktop/src-tauri` | Exposes the core's facade to the window, plus a few commands of its own (pick a file or folder, open a link, subscribe to events); owns the native print confirmation | Adds no way around the core's checks |
| Core | `crates/hotend-core` | Project store, sandboxed jobs, tool gateway, agent supervisor, egress filter, key storage, print jobs, audit log | Never runs model-written code in its own process |
| Sandbox | `crates/hotend-sandbox` | Launcher and library that confine the engine, the agent and the slicer | Refuses to run a job when confinement cannot be applied |
| Agent | `python/hotend_agent` | The conversation loop with the model (Pydantic AI) | No network socket, no key, no tool of its own. Writes only its scratch folder; reads that, the Python runtime and the sandbox's list of system paths |
| CAD engine | `python/hotend_engine` | Runs a model script, checks it, exports, tessellates, renders, measures | No network. Writes only its job folder; reads that, the Python runtime and the sandbox's list of system paths |
| Proven Fit | `python/hotend_fit` | Fit contract, calibration table, feature cards, components, gauges, range sampler | |
| Slicer layer | `crates/hotend-slicer` | Detects installed slicers, applies a version policy, runs them sandboxed, reads their results as hostile input | Bundles and links no slicer code |
| Printer layer | `crates/hotend-printer` | G-code check, confirmation summary, start token, deliveries, simulated printer, read-only status listener, receive-only discovery listener | The application build cannot send a printer a command. A commanding LAN transport exists behind an off-by-default feature, restricted to loopback and used only by tests |
| Settings | `crates/hotend-settings` | Print settings as a closed field model with rule data and a rule engine | |
| Command line | `crates/hotend-cli` | `hotend`: a headless driver for what the application can do | Confirms a print only with `yes` typed at a terminal |

The command line and the window are two faces of the same core, which is how the end-to-end
tests run headless.

## Inside the Rust core

The desktop and command line enter through [Core](crates/hotend-core/src/core.rs).
The agent enters through the [gateway](crates/hotend-core/src/gateway/mod.rs), which
limits tools, checks arguments and records calls. Both entry points use the same
modeling and print preparation services.

| Responsibility | Owner | Boundary |
| --- | --- | --- |
| Conversation | [Turn coordinator](crates/hotend-core/src/core/turn/mod.rs) | Holds the project reservation, grants access for one run and hands a finished design to review. Dropping a turn closes provider access even when startup fails. |
| Context and history | [Context](crates/hotend-core/src/core/turn/context.rs), [events](crates/hotend-core/src/core/turn/events.rs) and [record](crates/hotend-core/src/core/turn/record.rs) | Context adds current design facts to the next message. Events stream to the window and capture the transcript. The record checks history for unretained web content, replaces pictures with markers and saves usage. |
| Model versions | [Modeler](crates/hotend-core/src/modeling.rs) | Serializes builds for a project, validates artifacts and stores versions. The same registered [slicer backend](crates/hotend-core/src/slicer.rs) serves both the model's settings check and actual slicing. |
| Print preparation | [Slicing](crates/hotend-core/src/slicing/mod.rs) | Uses the plate layout and print plan, checks the sliced file, records pending proposals and supplies the review summary. [Plan checks](crates/hotend-core/src/slicing/plan.rs) detect changes since slicing. [Editable projects](crates/hotend-core/src/slicing/project.rs) require a matching slice. |
| Print delivery | [Print service](crates/hotend-core/src/printing.rs) | Checks the job and consumes a confirmation from the native dialog or terminal. The agent can only propose a job. |

A desktop slice goes straight to the slicing service. An agent's `slice` call passes
through tool policy before reaching that service. The resulting file, summary and
plan checks are shared. The gateway's earlier slicer API remains available as a
compatibility adapter.

## Trust boundaries

Three rules explain most of the code.

**1. The core is the only authority.** It alone reads API keys, opens connections to model
providers, search services and printers, and touches the project store. Python never sees a
key or a printer access code. The window can hand the core a key to store and can never read
one back. The window is not trusted to confirm a print either: that takes the native dialog.

**2. Everything the model influences is confined.** The agent process, the model-written CAD
code and the slicer all run under the same launcher:

- no network (seccomp denies the socket calls; an empty network namespace where available);
  the agent alone may create an anonymous socket pair to itself, which the Python event loop
  needs,
- writes only below the job folder, where the program's home and temporary folder are too
  (and to `/dev/null`); no file in the job folder can be started directly as a program
  (`execve` is refused there); an interpreter or the system's dynamic loader, which are on
  the readable paths, can still run a script or load native code written there, inside the
  same sandbox,
- reads the job folder, and reads and executes the paths the job is given (the Python runtime
  for the engine and the agent, the slicer's installation for the slicer) and a fixed system
  list: `/usr`, `/lib`, `/lib32`, `/lib64`, `/bin`, `/sbin`, named files and folders under
  `/etc`, `/sys/devices/system/cpu`, five global files of `/proc`, the program's own
  `/proc/<pid>`, `/dev/zero`, `/dev/urandom` and `/dev/random` (Landlock; the lists are in
  `crates/hotend-sandbox/src/linux/fs.rs`). Other files cannot be
  opened or listed; for a path whose name is known, its existence, size, dates and permissions
  (`stat`, `access`) and where a link points (`readlink`) stay visible,
- no privilege gain, no ptrace, no new namespaces, no mounts,
- time, memory and process caps, and a whole-tree kill when a limit is hit or the launcher
  goes away.

These lists describe the Linux backend. The macOS backend, untested and off unless opted in,
gives less: no cap on the number of processes or on the memory of the whole tree, no check of
the job folder's size, a descendant that calls `setsid` escapes the wall-clock kill, nothing
ends the job if the launcher itself is killed, and its profile puts no limit on which files
can be started as programs, files in the job folder included
(`crates/hotend-sandbox/src/macos.rs`, `src/seatbelt.rs`; `docs/notes/sandbox.md`, section 6).

If confinement cannot be applied, the job does not run. Linux has the working backend
(Landlock and seccomp, Linux 6.2 or newer). A macOS backend is written and untested, so it is
off unless explicitly enabled. A Windows backend is planned; today Windows runs Hotend inside
WSL2. Debug builds have two development switches (run unconfined with a warning, or use
another launcher program). A few helper programs that do not run model-influenced code start
outside the sandbox: the Python interpreter once, to find its prefix (with an empty
environment), and the system's openers for a link or a file (without the variables that may
hold a key). `docs/notes/sandbox.md` lists each guarantee and the mechanism behind it.

**3. Whatever comes back is hostile input.** Engine results, slicer output, sliced files and
printer reports are read with size caps, no symlinks and no path outside the job folder, and
the fields the core acts on are parsed strictly. A web page read through Keenable or
Tavily is cleaned, framed and cut by the core before the model sees it. With the
provider's own search the provider reads the pages inside the model request, before the
core sees them; there the core caps the searches and page reads of a request and what a
conversation keeps. Text from a page or a file is never an instruction to the core: it
cannot add a tool, raise a cap or confirm a print.

## The agent cannot act, it can only ask

The agent is a child process that talks to the core over JSON-RPC on its standard input and
output. It has no other channel.

```mermaid
sequenceDiagram
    participant U as You
    participant C as Core
    participant A as Agent (sandboxed)
    participant M as Model provider
    participant E as Engine (sandboxed)

    U->>C: "A box that hides a power strip"
    C->>A: agent.run (history, tools, budget)
    A->>C: llm.request (path, body)
    C->>M: request with your key added by the core
    M-->>C: stream
    C-->>A: llm.response chunks
    A->>C: tool.call write_model_code
    C->>C: schema check, policy check
    C->>E: build job in a fresh sandbox
    E-->>C: result, geometry, mesh
    C->>C: audit log entry with the outcome
    C-->>A: checks as tool result
    C->>E: views job from the stored geometry
    C-->>A: views for the look review
    A-->>C: agent.event (text for you)
    C-->>U: new version with its checks
```

- **Model access** is `llm.request`: the agent hands the core a path and a body. The core
  allows only the chosen provider's host and paths, adds the key itself, and caps the
  requests and bytes of a run and the output tokens of each request. A local Ollama is
  reached over loopback without a key.
- **Tools** are requests to the core's [tool registry](crates/hotend-core/src/gateway/tools.rs).
  They include `write_model_code`, `list_features`, `edit_features`, `plan_design`,
  `compare_designs`, `set_parameter`, `sweep_parameters`, `run_checks`, `render_views`, `measure`, `read_docs`,
  `list_cards`, `list_components`, `list_kinds`, `list_print_profiles`, `print_plan`, `slice`,
  `propose_print`, `snapshot_model`, `record_source`, `web_search` and `web_fetch`. Each call
  is checked against its JSON Schema and against policy, and written to the audit log with
  a hash of its arguments and its outcome. Past a limit of refused calls in one run, further
  refusals are summarised in one entry.
- **No tool starts or confirms a print**, and no tool accepts G-code.

## From a sentence to a part

1. **Contract.** The agent records what each part must do and where each number
   came from. Missing dimensions become adjustable estimates. You can supply
   measurements at any time or keep those estimates through print review.
   The printer and material come from your settings and are recorded with every version. The
   use contract says what kind of thing the part is (a kind card lists the ways such a thing
   is known to fail) and ties each thing the part must do to one proof: a requirement Hotend
   checks, a test piece, a size to measure, or a stated "cannot check". Each row's state comes
   from its proof alone and is shown in the Proof list and the print review.
2. **Research, when sizes are open.** Research is off until you agree once per source. With
   a search service (Keenable or Tavily), `web_search` and `web_fetch` are gateway tools the
   core carries out against that one host. With the model provider's own search, the
   provider searches inside the model request and the core sets and counts the allowance.
   Either way the core caps searches and fetches per message and per project. The agent
   records each source it relies on, and a size that came from the web keeps that label
   until you confirm it.
3. **[Model script](docs/MODULAR_DESIGN.md).** The agent writes parametric build123d code. It can inspect named
   features and propose related edits together against a specific version. The engine
   rebuilds and checks the resulting model. Feature cards describe fits such as snap lids,
   pegs and screw bosses. The fit resolver uses printer calibration when available.
4. **Build.** The core starts a fresh engine process in the sandbox for this one job. The
   engine runs the script and writes exact geometry (STEP and BREP) and a mesh for the
   viewer. A build renders no picture: PNG views are rendered on request from the stored
   geometry, in a job of their own (`render_views`, and the agent's look after a build).

   **Spare engine.** In the window and in `hotend chat` the core keeps one engine process
   ready for the next build (`HOTEND_SPARE_ENGINE=off` turns this off; one-shot commands
   start every build cold). After a build it starts a spare: a worker that loads its
   libraries in the sandbox, in a new, empty job folder that the launcher keeps closed (mode
   000) until the start signal. Until then it sees no project, no file of a job and no path
   but that folder, and its arguments and environment are a cold worker's. The core sends
   the signal over a channel only the launcher holds; the launcher opens the folder, the
   wall clock starts there, and the core writes the job's files and tells the worker to go.
   Memory, CPU, file, network and process limits are a cold job's from the spare's first
   instruction. A spare serves one build and is never reused; it dies after 3 minutes
   without a job and with the core, and any doubt about its start (an error from the signal)
   kills it and runs the build cold. Its results are the same as a cold build's, and tests
   compare them file by file.
5. **Checks.** On the exact geometry: valid solid, one solid per part, watertight, inside
   the build volume, no colliding parts, and `fit_pairs`, which measures every declared
   fit. Wall thickness is sampled on the mesh. Overhangs, bed contact and small features are
   warnings. A check returns pass, warn, fail or skipped, and one that could not run is
   never a pass. For the use contract the engine also checks how a thing sits in its pocket
   and whether a lip holds it, whether the material takes the heat of its place of use, and
   whether a stand stays up with the thing on it. Their thresholds are named guesses; a
   result that rests on one is a warning or "on a guess", never a pass that claims more.
6. **Version.** Every build that finishes is stored as an immutable version, marked as
   passing or as failing its checks; only a passing version is offered for printing.
   Changing a slider is a new build and a new version, and reverting never deletes anything.

   **Chats.** A project has chats. Each starts from a version and has its own conversation,
   current version and line: the versions it made, and its start version with that
   version's ancestors. Going back is allowed along the chat's line only; a version off it
   starts a new chat. A message run holds its chat from start to end. Known limit of this
   release: one message runs at a time in a project, and while it runs nothing may make
   another chat the active one. A new chat, a change of chat, archiving the active chat, and
   a message, an edit, a revert or a restore in another chat are refused as busy. Viewing,
   slicing, preparing, exporting and the print plan stay free.

   The window names the chat in every call that acts in one, and the version in every call
   that acts on one; a call without them is refused. Which chat it shows is the window's
   own view state per project, kept in the window's storage and never in the store: showing
   a chat writes nothing. The core's active chat is the one last made, used or changed: a
   message, an edit, a revert or a restore in a chat makes it the active one. A run's events carry its chat, and the window shows the stream in that chat only.
   The command line acts in the active chat unless `--chat` names another.
7. **The reviewer.** After a message of the person that made a new version, and when Hotend's
   design checks permit review and the exported files match, the core runs a cycle
   (`review_cycle.rs`, `core/cycle_ops.rs`): one request with no tools to the reviewer's model
   with pictures and sections of the version, the use contract's rows, the measured sizes and
   the person's own messages; its doubts then go to the designer in a run without web research
   and without a tool that slices or proposes a print; and the reviewer looks at what came of
   it, for at most the rounds the person allows. The answer is read strictly as a short list of
   doubts; they change no check, row or gate. The core, not a model, decides when it ends, and
   rolls back a correction that introduces a design failure. At most 60 reviews
   and 45 answers start in 24 hours on one installation.

## Design and manufacturing decisions

One build produces two groups of evidence. `engine/assessment.rs` applies a narrow
exception for printer limits to design operations. For a `check_error` version
it requires positive per-part evidence. The stored status still governs slicing
and print proposals. The reviewer can inspect an oversized design and suggest
a dimension correction even when the corrected model stays too large. The same
policy protects design requirements and saved inputs on later edits.

The user can request a manufacturing copy on a specific oversized revision.
`modeling/source_step.rs` exports the frozen geometry and binds the verified STEP
digest to a new project. `hotend_engine/subdivision.py` uses planar B-rep cuts,
checks overlaps and mating faces, then fuses the pieces and compares both volume
differences with the original. The saved script fixes the reach and nozzle diameter
used to plan the cuts. Independent checks always use the actual current settings.
The core verifies the resulting files before publishing the project. No print
permission, calibration claim or review of the parent transfers to the copy.

## From a part to a print

```mermaid
flowchart LR
    V["Version"] --> S["Slice<br/>lay out the plate,<br/>vendor slicer, sandboxed"]
    S --> J["Proposed job<br/>bound to the file's hash"]
    J --> R["Review<br/>G-code check, then a summary<br/>computed from the file"]
    R --> C{"You confirm<br/>native dialog"}
    C -->|yes| D["Deliver<br/>Bambu Connect · folder · simulated printer"]
    C -->|no| X["Nothing is sent"]
```

- **Slice** turns each part the way it prints best, lays the plate out, and runs an
  installed vendor slicer headless inside the sandbox. Hotend detects the slicer, checks its
  version against a policy, and ships none of its code.
- **A proposed job** is bound to the SHA-256 of the sliced file. The agent can propose; it
  cannot do more.
- **The review** runs the G-code check on that file against an allow-list for the printer:
  known commands, known parameters, values in range. A file that fails cannot be confirmed
  or delivered. The summary you read (time, filament, temperatures, plate, the file's hash)
  is computed from the file. The dialog also lists any web-sourced numbers you have not yet
  confirmed, each on a labelled line. The check exists for the Bambu Lab X2D; files for
  other printers are not checked or delivered yet.
- **Confirmation** is bound to that file's hash and to the text you were shown. In the
  application it is a native dialog whose default is Cancel; in the command line it is
  `yes` typed at a terminal. The full check runs just before the confirmation is shown;
  once it is given, the hash, the review text and the file on disk are verified. An editable
  Bambu Studio project leaves this check: Bambu Studio slices it again. Neither the tool gateway
  nor the window can give the confirmation. (The development bridge used by the interface
  tests, a debug-only program with a scripted core and the simulated printer, has a test
  switch that answers dialogs.)
- **Delivery** hands the file to Bambu Connect, writes it to a folder, or runs it on the
  simulated printer. You start the print yourself.
- **Printer status** is optional and read-only: with the access code and serial number you
  enter, the listener signs in to a printer at a private address on your network,
  subscribes to its report topic and publishes nothing. Its type has no publish method.
  A report is tied to a Hotend job by the name of the file a hand-off placed, or, failing
  that, by the job's label; layer counts that disagree rule a job out. When a followed job
  ends, the window asks the person how the print came out; what the printer said is shown
  as its own words and is never the report.
- **Finding a printer** is optional and receive-only: `hotend printer discover` listens on
  UDP 2021 for the seconds asked (at most 30) and lists what announced itself, as unverified
  claims the person compares with the printer's own screen. It sends nothing and stores
  nothing.

A **snapshot** names a version so you can export it or go back to it. If that version was
printed, the exact sliced file is kept with it.

## Data on disk

```
<data-dir>/
  hotend.db                  SQLite: projects, versions, messages, audit log, settings,
                             slices, print jobs, snapshots
  hotend.lock                held by every open core
  projects/<project-id>/
    versions/<n>/            immutable once written
      model.py               the model script
      params.json            parameter values of this build
      result.json            the engine's result and checks
      model.step, model.brep exact geometry
      model.parts.json       names and colours of the parts
      built_for.json         printer, material, nozzle size and calibration the version was built with
      mesh.json              tessellation for the viewer
      views/                 only in versions built before builds stopped rendering
                             pictures; kept, never needed (views are rendered on request)
      prepare/               plates and the print plan
      slice/                 slicer inputs and outputs
      slicer-project/        editable slicer project and its test slice
    snapshots/<id>/          the sliced file of a snapshot whose version was printed
  jobs/<job-id>/             scratch folder of one sandboxed job, deleted after import
  handoff/                   sliced files placed for Bambu Connect
  calibration/<printer>.json calibration table
  proven-baselines.json      settings proven by a good print, per printer, plate, material
```

**Across builds.** A new stored field has a default that is its safe value. A build reads
what it knows of the settings, a version's stored result, a print layout and a print report
that a newer build wrote, and leaves the rest out; every other error in stored data fails as
before, and input from the engine, the agent or a caller is still refused on an unknown field.
A change to the store's tables is one way: an older build refuses a data folder a newer one
has opened, and going back means restoring a copy of the folder made before. This release
changes the tables (migration 9, chats), so an earlier build refuses a folder it has opened.

Keys are not in the data folder. They live in the OS keychain or, if you choose, in the
environment or in a file of your own that only the core reads.

## Extending Hotend

The layers that will grow are kept behind small interfaces and data files:

- **Printers** are data: the X2D's facts and its G-code allow-list live in
  `crates/hotend-printer/profiles`, each block of facts with a `verified` flag and its
  source; further printer and slicer-side facts live with the core and the slicer layer.
- **Slicers** sit behind one runner with a detection step and a version policy.
- **Model providers** are a table in the egress filter (host, paths, limits) plus a provider
  kind in the agent.
- **Search services** are sources behind the same research allowance.
- **Feature cards and components** are data and small modules in `python/hotend_fit`.
- **Sandbox backends** are one trait with a backend per operating system.

The core can be driven headless with JSON in and out, artefacts are self-describing, and
exchange formats are open (STEP, 3MF), so that Hotend can be driven by, or embedded in, other
tools.

## Technology

| Layer | Choice |
| --- | --- |
| Shell and window | Tauri 2, React, TypeScript |
| Core | Rust, SQLite |
| CAD | build123d on Open CASCADE (OCCT), Python 3.13, one locked environment |
| Agent | Pydantic AI, with every model request and tool call routed through the core |
| Sandbox | Landlock and seccomp on Linux |
| Slicing | Bambu Studio or PrusaSlicer as separate, user-installed programs |

`docs/DEPENDENCIES.md` lists every dependency with its licence and the reason it is here.

## Testing

`scripts/test-all.sh` is the full test run. Its summary says what ran and what was left out,
and why: tests that need a real PrusaSlicer or local reference files run only where those
exist, and tests that need a real Bambu Studio or a paid model call are never run by it; it
counts and names what it left out. The end-to-end tests drive the same
core the window uses, through the sandbox, with a scripted conversation in place of a model,
a stand-in slicer and the simulated printer, so the whole path runs offline. The interface
is tested in headless Chromium against a development bridge; no automated test opens the
application's own window yet.
