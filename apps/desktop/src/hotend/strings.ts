// Every string Hotend's screens show (DESIGN_SPEC 11), in one catalogue so that
// translation is possible later. Sentences of the engine and the core are shown word for
// word and are not here.
import { count, duration } from "./format";

const problems = (n: number) => count(n, "problem", "problems");
const notes = (n: number) => count(n, "note", "notes");
const estimates = (n: number) => count(n, "estimate", "estimates");
/** The end of a range with its unit as people write it: "200 mm", "45°" (no space before the
 *  degree sign), "5" without a unit. */
const rangeEnd = (max: string, unit: string) => (unit === "°" ? `${max}°` : unit ? `${max} ${unit}` : max);

/** A label inside a sentence: its first letter small, unless the word is an abbreviation
 *  ("Camera opening" -> "camera opening", "USB-C port" stays). */
export function lowerFirst(label: string): string {
  const [first = "", second = ""] = label;
  return second !== "" && second === second.toUpperCase() && second !== second.toLowerCase() ? label : first.toLowerCase() + label.slice(1);
}

export const S = {
  app: "Hotend",
  printerTag: "Simulated",
  home: {
    question: "What do you want to make?",
    placeholder: "Describe it. Sizes are optional.",
    send: "Start designing",
    projects: "Projects",
    empty: "Your projects will appear here.",
    exampleTag: "Example",
    exampleTitle: "Cable box with a snap-on lid",
    exampleLine: "Open it to look around",
    // What is true of the example as it opens.
    exampleUnder: "Two parts · 3 estimated sizes",
    exampleName: "Cable box (example)",
    exampleNote: "The bundled example: a cable box with a snap-on lid",
    exampleBuilding: "Building the example…",
    noKey: "Add an AI key to start.",
    search: "Search projects",
    noMatch: "No project has that name.",
    folderFailed: "Hotend could not open its project folder.",
    tryAgain: "Try again",
    healthFailed: "Open This computer",
    open: (name: string) => `Open ${name}`,
  },
  suggestions: [
    "A box that hides a power strip, with a snap-on lid",
    // A number and its unit stay on one line.
    "A wall hook for a 32\u00a0mm pipe, held by two screws",
    "A drawer divider for cutlery, 300\u00a0mm long",
  ],
  card: {
    nothing: "Nothing built yet",
    problems: (n: number) => problems(n),
    toMeasure: estimates,
    notes: (n: number) => `${notes(n)} to review`,
    ready: "Ready",
    printing: (percent: number | null) => (percent === null ? "Printing" : `Printing ${percent}\u00a0%`),
    simulatedPrint: (percent: number | null) => (percent === null ? "Simulated print" : `Simulated print · ${percent}\u00a0%`),
    working: "Hotend is working…",
    // A job of the project asks for a report: the printer reported its end.
    reportAsked: "The printer reports a print ended: report it",
  },
  stages: { design: "Design", prepare: "Prepare", print: "Print", switch: "Stage" },
  marks: {
    busy: "working",
    problem: (n: number) => problems(n),
    problemPlain: "a problem",
    measure: "uses estimates",
    attention: "needs you",
    done: "done",
    sim: "simulated, nothing made",
  },
  studio: {
    gone: "This project is not here any more.",
  },
  error: { details: "Details" },
  titlebar: {
    home: "Home",
    conversation: "Conversation",
    inspector: "Numbers",
    settings: "Settings",
    projectMenu: "Project",
    newText: "Hotend wrote something",
  },
  project: {
    export: "Export files…",
    exportTitle: "Export files",
    exportGo: "Choose a folder and export…",
    exportClose: "Close",
    exporting: "Exporting…",
    exported: (n: number) => `${count(n, "file", "files")} saved.`,
    exportFolderTitle: "Choose a folder for the exported files",
    formats: { step: "STEP", "3mf": "3MF", stl: "STL" } as Record<string, string>,
    formatNotes: {
      step: "exact shape, for other CAD programs",
      "3mf": "all parts, for a slicer",
      stl: "one mesh per part",
    } as Record<string, string>,
    folder: "Files",
    copyPath: "Copy path",
    copied: "Copied",
  },
  stage: {
    empty: "Nothing here yet. Describe what you want to make.",
    emptyHint: "The part appears here as soon as Hotend has built it.",
    plate: (name: string, x: number, y: number) => `${name} · plate ${x} × ${y} mm · Simulated`,
    plateShort: (x: number, y: number) => `Plate ${x} × ${y} mm · X2D Simulated`,
    // With a linked printer the plate is the real printer's.
    plateLinked: (name: string, x: number, y: number) => `${name} · plate ${x} × ${y} mm`,
    plateShortLinked: (x: number, y: number) => `Plate ${x} × ${y} mm · X2D`,
    fit: "Fit",
    views: "Views",
    cut: "Cut open",
    cutTitle: "Cut open",
    cutPlanes: { x: "Across", y: "Along", z: "From the top" },
    cutSlider: "Where the cut is",
    viewNames: { iso: "Corner", front: "Front", top: "Top", right: "Right" },
    solidHint: (grams: string) => `About ${grams} if it were printed completely full. Prepare gives the real weight.`,
    partShown: "Shown. Click to hide.",
    partHidden: "Hidden. Click to show.",
    hide: (part: string) => `Hide ${part}`,
    show: (part: string) => `Show ${part}`,
    view3d: (project: string, parts: string, size: string) => `3D view of ${project}: ${parts}, ${size}`,
    view3dEmpty: (project: string) => `3D view of ${project}: nothing built yet`,
    noView: "This version has no 3D view.",
    noWebgl: "This computer cannot show 3D here.",
    openComputer: "Open This computer",
    picked: (part: string, place: string) => `${part} · ${place}`,
    pickedAt: (where: string) => `Near ${where}`,
    places: {
      face: {
        top: "the top",
        bottom: "the bottom",
        long: "a long side",
        short: "a short side",
        side: "a side",
        inside: "an inside face",
      },
      edge: {
        top: "an edge at the top",
        bottom: "an edge at the bottom",
        long: "an edge of a long side",
        short: "an edge of a short side",
        side: "an upright edge",
        inside: "an inside edge",
      },
      vertex: {
        top: "a corner at the top",
        bottom: "a corner at the bottom",
        long: "a corner on a long side",
        short: "a corner on a short side",
        side: "a corner",
        inside: "an inside corner",
      },
      unknown: { face: "a face", edge: "an edge", vertex: "a corner" },
    },
    mention: "Mention in message",
    mentionText: (part: string, place: string, where: string | null) =>
      where === null ? `On the ${part}, at ${place}: ` : `On the ${part}, at ${place} (near ${where}): `,
    clearPick: "Clear",
    printCaption: (x: number, y: number) => `Plate ${x} × ${y} mm · X2D Simulated · drawn from the layer count`,
    printCaptionHint: "The picture is drawn from the printer's layer count. There is no camera in this version.",
    stopped: "Hotend was stopped. Send your description again to build it.",
    moreParts: (n: number) => (n === 1 ? "+1 part" : `+${n} parts`),
    showAllParts: "Show all",
    simBand: "Simulated printer: nothing is being printed",
  },
  verdict: {
    noKey: "Add an AI key to start designing.",
    openSettings: "Open Settings",
    openExample: "Open the example",
    working: (line: string) => `Hotend is working: ${line}`,
    stop: "Stop",
    stopping: "Stopping…",
    rebuilding: (label: string, value: string) => `Rebuilding with ${label} ${value}`,
    rebuildingAgain: "Rebuilding with your printer's measurements",
    slow: (doing: string) => `Taking longer than usual: ${doing.charAt(0).toLowerCase()}${doing.slice(1)}`,
    rebuildFailed: (still: string) => `Could not rebuild. Still at ${still}.`,
    looking: (n: number, of: number) => `Looking at v${n} of ${of}`,
    backTo: (n: number) => `Back to v${n}`,
    use: (n: number) => `Use v${n}`,
    refused: (label: string, value: string, still: string) => `${label} ${value} does not build. Still at ${still}.`,
    sizeProblem: (label: string, value: string, n: number, title: string) =>
      n === 1 ? `${label} ${value} gives 1 problem: ${title}` : `${label} ${value} gives ${problems(n)}`,
    undo: "Undo that change",
    ok: "OK",
    stoppedEmpty: "Stopped before anything was built.",
    sendItAgain: "Send it again",
    askFix: "Ask Hotend to fix it",
    showMe: "Show me",
    showAll: "Show all parts",
    problem: (n: number, title: string) => (n === 1 ? `1 problem: ${title}` : `${problems(n)} to fix`),
    guesses: (n: number) => count(n, "unverified detail", "unverified details"),
    // The first estimate also names the dimension and current value.
    firstGuess: (label: string, value: string, n: number) =>
      n === 1 ? `${label} ${value} is an estimate` : `${label} ${value} and ${n - 1} more are estimates`,
    reviewEstimates: "Review estimates",
    prepareEstimates: "Prepare with estimates",
    prepareAnyway: "Prepare anyway",
    readyNotes: (n: number) => `${notes(n)} to review before printing`,
    readIt: "Read it",
    reviewChecks: "Review checks",
    ready: "Ready to prepare",
    prepare: "Prepare",
    // Prepare
    nothingToPrepare: "Nothing to prepare yet.",
    nothingToPrint: "Nothing to print yet.",
    goDesign: "Go to Design",
    fixFirst: (n: number) => `Fix ${problems(n)} in Design first.`,
    layingOut: "Laying out the plate",
    doesNotFit: (name: string) => `The ${name} does not fit on a plate. Turn it, or make it smaller.`,
    slicing: (plate: number) => `Slicing plate ${plate}`,
    noSlicer: "No slicer is set up, so there is no time or weight yet.",
    sliceAgain: "Slice again",
    changed: "Changed since the last slice.",
    previewsOutdated: "Sliced before Hotend drew plate previews.",
    fitsOne: "Fits on one plate.",
    checkInsertion: "Check the insertion path.",
    fitsMany: (n: number, showing: number) => `Fits on ${n} plates. Showing plate ${showing}.`,
    slice: "Slice",
    sliced: (time: string, grams: string, rough: boolean) =>
      rough ? `Sliced (rough): about ${time} · about ${grams}` : `Sliced: ${time} · ${grams}`,
    slicedPlate: (plate: number, of: number, time: string, grams: string, rough: boolean) =>
      rough
        ? `Plate ${plate} of ${of} sliced (rough): about ${time} · about ${grams}`
        : `Plate ${plate} of ${of} sliced: ${time} · ${grams}`,
    review: "Review print",
    reviewPlate: (plate: number) => `Review plate ${plate}`,
    // A region of the part printed alone first, to try an opening that rests on a guess.
    // No time: a share of the whole print's time would be too low (every print has its start
    // routine and heating); the piece's own time shows once it is sliced.
    testFirst: (label: string, grams: string) => `Test the ${lowerFirst(label)} first (about ${grams})`,
    slicedTestPiece: (label: string, time: string, grams: string, rough: boolean) =>
      rough ? `Test piece of the ${lowerFirst(label)} sliced (rough): about ${time} · about ${grams}` : `Test piece of the ${lowerFirst(label)} sliced: ${time} · ${grams}`,
    sliceWhole: "Slice the whole part",
    backToWhole: "Back to the whole part",
    // Print
    sliceFirst: "Slice this version first.",
    goPrepare: "Go to Prepare",
    waitingDialog: "Waiting for your answer in the Hotend dialog",
    waitingStart: (clock: string) => `Waiting for the printer to start · ${clock}`,
    gettingReady: (what: string) => `Getting ready: ${what}`,
    printing: (layer: number | null, total: number | null, percent: number | null) =>
      layer !== null && total !== null
        ? `Printing · layer ${layer} of ${total}`
        : percent !== null
          ? `Printing · ${percent} %`
          : "Printing",
    finished: "Finished.",
    finishedSim: "Simulated print finished. Nothing was made.",
    finishedPlate: (plate: number, of: number) => `Plate ${plate} of ${of} finished.`,
    goPlate: (plate: number) => `Go to plate ${plate}`,
    backDesign: "Back to Design",
    runAgain: "Run it again",
    cancelledSim: "Simulated print stopped. Nothing was made.",
    printAgain: "Print again",
    reviewAgain: "Review again",
    notStarted: "The printer accepted the job but did not start.",
    failed: "The printer stopped.",
    cancelled: "Stopped. Nothing more will be printed.",
    saved: "Saved to the folder.",
    // Hotend saves the file; Bambu Connect was asked to import it only when `opened` says
    // so (the core's record). Either way the person chooses the printer and presses Print.
    handedOff: (opened: boolean) =>
      opened
        ? "Saved, and Bambu Connect was asked to import it. Choose the printer and press Print there."
        : "Saved for Bambu Connect. Import it there, choose the printer and press Print.",
    cannotSend: "This print cannot be sent yet.",
    backPrepare: "Back to Prepare",
    checking: "Checking the sliced file",
    checkNumbers: "Check the numbers, then start",
    offline: "Lost contact with the printer.",
  },
  talk: {
    you: "You",
    hotend: "Hotend",
    placeholderEmpty: "Describe what you want to make",
    placeholder: "Ask for a change…",
    working: "Hotend is working",
    send: "Send",
    stop: "Stop",
    olderVersion: (n: number) => `Messages change v${n}, the current version.`,
    noKey: "Add an AI key to talk to Hotend.",
    otherProvider: (provider: string) =>
      `This project was started with ${provider}. Switch back to it in Settings to continue the conversation.`,
    notRemembered: "Hotend will not remember this part of the conversation.",
    stoppedAt: (n: number) => `Stopped. v${n} is still here.`,
    stoppedNothing: "Stopped. Nothing was made.",
    answerCut: "The AI reached its output limit. This answer is incomplete. Ask it to continue.",
    // An answer in words alone took no steps and says so.
    noSteps: "Answered without changing the part",
    tokens: (tokens: string) => `${tokens} tokens used`,
    showSteps: (n: number) => `Show steps (${n})`,
    hideSteps: (n: number) => `Hide steps (${n})`,
    proposed: "Hotend prepared a print for you to review.",
    goPrint: "Go to Print",
    sending: "Sending…",
    // The pictures waiting for the next message (the message box).
    pictures: {
      attach: "Add a picture",
      alt: (n: number) => `Picture ${n} for your message`,
      removeOne: (n: number) => `Take picture ${n} off the message`,
      notAgreed: "The pictures were not sent: you did not agree. Your message is still here.",
      asking: "Waiting for your answer in Hotend's dialog…",
    },
    // Next to an answer that would have looked something up with web research off.
    research: {
      turnOn: "Turn on web research",
      why: (lookup: string) => lookup ? `Web research is optional. Hotend could look up ${lookup}` : "Web research is optional.",
      on: "Web research is on. You can ask Hotend to check these details online.",
      declined: "Web research stays off. You can continue with estimates.",
      asking: "Hotend is asking you in a window of its own. If you do not see it, look behind this one.",
      chooseSource: "Choose a web research source",
      settings: "Web research settings",
      // Why the run had no research, for each state of the core but "not agreed yet".
      reasons: {
        noSource: "No web research source is chosen.",
        off: "Web research is off for this project.",
        needs_key: "The search service needs an API key.",
        provider_refused:
          "Your AI provider refused web search for this account. Choose another search service in Web research settings.",
        // The chosen source cannot be used, and the core gave no reason.
        unusable: "The chosen web research source cannot be used.",
        unsupported_provider: "This AI provider has no web research in Hotend.",
        budget: "This project has used its web research allowance.",
      },
    },
  },
  work: {
    thinking: "Thinking…",
    inspectingFeatures: "Reading model features…",
    editingFeatures: "Editing model features…",
    writing: (note: string | null) => (note ? `Writing the model: ${note}` : "Writing the model…"),
    changing: (label: string | null) => (label ? `Changing ${label}…` : "Changing a size…"),
    checking: "Checking it…",
    looking: "Looking at it…",
    measuring: "Measuring…",
    reading: "Reading the manual…",
    slicing: "Slicing…",
    proposing: "Getting a print ready for you to review…",
    planningSizes: "Checking possible dimensions…",
    comparing: "Comparing two designs…",
    trying: "Trying a few sizes…",
    planning: "Looking at the print plan…",
    profiles: "Looking up the print settings…",
    snapshotting: "Saving a snapshot…",
    searching: "Searching the web…",
    fetching: "Reading a web page…",
    sourcing: "Saving a source…",
    other: "Working…",
  },
  steps: {
    readFeatures: "Read model features",
    readFeaturesFailed: "Could not read model features",
    editedFeatures: (version?: number) => version === undefined ? "Edited model features" : `Edited model features · v${version}`,
    editFeaturesFailed: "Could not edit the selected features",
    wrote: (version: number | null) => (version === null ? "Wrote the model" : `Wrote the model · v${version}`),
    wroteFailed: "The model did not build, trying again",
    set: (label: string, value: string, version: number) => `Set ${label} to ${value} · v${version}`,
    setPlain: "Changed a size",
    setFailed: "That size does not build",
    checked: "Checked it",
    looked: "Looked at it",
    measured: "Measured it",
    sliced: (time: string, grams: string) => `Sliced: ${time}, ${grams}`,
    slicedPlain: "Sliced it",
    sliceFailed: "Could not slice",
    proposed: "Prepared a print for you to review",
    proposeFailed: "Could not prepare a print",
    read: "Read the manual",
    plannedSizes: "Explored dimensions without saving",
    planningFailed: "Could not explore dimensions",
    compared: "Compared two designs without saving",
    comparisonFailed: "Could not compare the designs",
    tried: "Tried a few sizes",
    triedFailed: "Could not try those sizes",
    planned: "Looked at the print plan",
    profiles: "Looked up the print settings",
    snapshot: "Saved a snapshot",
    snapshotFailed: "Could not save the snapshot",
    searched: "Searched the web",
    searchFailed: "Could not search the web",
    searchLimit: "Search limit for this message reached. Send another message to search more.",
    fetched: "Read a web page",
    fetchFailed: "Could not read a web page",
    fetchLimit: "Page-read limit for this message reached. Send another message to read more.",
    sourced: "Saved a source",
    sourceFailed: "Could not save a source",
    /** A tool this build of the window does not know yet. */
    other: "Took another step",
  },
  marker: {
    written: "Hotend",
    featureEdit: "Feature edit",
    sizeSet: (label: string, value: string) => `${label} set to ${value}`,
    sizeChanged: "A size changed",
    builtAgain: "Built again with your printer's values",
    sizeChange: (label: string, from: string, to: string) => `${label} ${from} → ${to}`,
    nowPasses: (titles: string) => `Now passes: ${titles}`,
    nowFails: (titles: string) => `Now fails: ${titles}`,
    same: "Same sizes, same proof.",
    look: (n: number) => `Look at v${n}`,
  },
  runError: {
    noKey: (provider: string) =>
      `There is no AI key for ${provider}. Add one, then send the message again. Nothing was lost.`,
    busy: "Hotend is still working on the last message.",
    stopIt: "Stop it",
    messageLimit: "Your message limits stopped the next AI request.",
    budget: (requests: number, version: number | null) =>
      `Hotend reached the limit of ${count(requests, "AI request", "AI requests")} for this message and stopped${version === null ? "" : ` at v${version}`}.`,
    continue: "Continue",
    continueText: "Continue.",
    limit: (version: number | null) =>
      version === null
        ? "This message reached Hotend's limit for one run."
        : `This message reached Hotend's limit for one run. The part is at v${version}.`,
    refusals: "Hotend stopped this run because the AI kept asking for things it is not allowed to do.",
    tryAgain: "Try again",
    sendAgain: "Send again",
    sandbox: "Hotend cannot run AI-written models safely on this computer, so it did not run this one.",
    openComputer: "Open This computer",
    other: "Hotend could not finish this message.",
    unchanged: "Your project is unchanged.",
    partAt: (version: number) => `The part is at v${version}.`,
    provider: {
      key_rejected: (provider: string) => `${provider} did not accept the AI key. Check the key in Settings, then send the message again.`,
      rate_limited: (provider: string) =>
        `${provider} is not taking more requests from this key right now: the limit or the credit is used up. Wait a minute, or check your account there, then send it again.`,
      provider_unreachable: (provider: string) => `Hotend could not reach ${provider}. Check the internet connection, then send it again.`,
      model_not_found: (provider: string, model: string | null) =>
        model ? `${provider} does not know the model “${model}”. Choose another model in Settings.` : `${provider} does not know this model. Choose another model in Settings.`,
    },
    openSettings: "Open Settings",
  },
  rules: {
    title: "Dimension rules",
    missing: "Dimension rule",
    skipped: "The dimension rule could not be checked.",
    holds: "The exact formula holds across the slider ranges with other inputs fixed.",
    fixed: "This rule holds for the fixed inputs.",
    counterexample: "These sizes satisfy the rule. Some settings in the range break it.",
    unknown: "These sizes satisfy the rule. The full range is unverified.",
    conflict: "The rules cannot all hold within the slider ranges with other inputs fixed. Review the conflicting limits.",
    failed: "These sizes break the rule. Review the dimensions and limits.",
    precision: "CAD loses precision in a calculated dimension. Adjust the inputs or ask for a different formula.",
    scope: "Ranges and assumed tolerances use exact arithmetic. Hotend checks nominal CAD inputs for rounding only at the current settings. Verify solids and physical fit separately.",
    nominal: (met: boolean) => `Nominal CAD inputs ${met ? "pass" : "fail"} this rule. Tolerance offsets apply only to the formula.`,
    witness: "Settings that break the rule",
    proposed: "Possible inputs to rebuild and check",
    varies: "Sliders checked",
    offsets: (values: string) => `Worst case with assumed tolerances · ${values}`,
    unresolved: "Hotend found no verified suggestion. Review these limits or ask for a design change.",
    conflicts: "Conflicting rules",
    values: (left: string, right: string) => `Left side ${left} · Right side ${right}`,
    inspect: (name: string) => `Inspect ${name}`,
    review: (name: string) => `Review rule · ${name}`,
    range: (name: string) => `Range warning · ${name}`,
    blocked: (name: string) => `Blocked by ${name}`,
    changed: (name: string) => `Dimension rule · ${name}`,
  },
  motion: {
    sampled: (name: string) => `Sampled motion · ${name}`,
    continuous: (name: string) => `Continuous translation · ${name}`,
    incomplete: "Motion check incomplete",
    all: "No overlap above the CAD tolerance along the full translation. Physical fit remains untested.",
    some: (count: number, partial: string) =>
      `No overlap above the CAD tolerance at ${count} sampled positions. Travel between them remains unverified${partial}. Physical fit remains untested.`,
    partial: (sampled: number, pairs: number) => ` for ${sampled} of ${pairs} part pairs`,
    collision: (parts: string, overlap: string, fraction: string, method: string) =>
      `${parts} overlap by ${overlap} mm³ at ${fraction}% of travel (${method}). Adjust the path or leave more room.`,
    sweep: "box sweep",
    sample: (step: number, steps: number) => `sample ${step}/${steps}`,
  },
  requirements: {
    calculated: (value: string) => `From CAD · ${value}`,
    changed: (n: number) => `${n} changed`,
    since: (n: number) => `Changes since v${n}`,
    added: "Added",
    removed: "Removed",
    target: "Target changed",
    source: "Source changed",
    checked: "Checked in CAD",
    needsCheck: "Needs review",
    needsMeasure: "Uses an estimate",
    needsTest: "Check the fit",
    unmet: "Not met",
    gauge: "Try the fit gauge for this printer.",
    print: "Print evidence",
    measure: (label: string) => `Review ${label}`,
    titleFor: (id: string) => `Review ${id} in Proof`,
    min: (target: string) => `At least ${target}`,
    max: (target: string) => `At most ${target}`,
    sizeSource: (name: string, value: string, source: string) => `${name} · ${value} · ${source}`,
    count: (total: number, toMeasure: number) => `${total} ${total === 1 ? "requirement" : "requirements"}${toMeasure ? ` · ${estimates(toMeasure)}` : ""}`,
  },
  sizes: {
    title: "Sizes",
    groups: { measure: "Estimates", choices: "Your choices", fixed: (n: number) => `Fixed · ${n}` },
    guess: "Estimate",
    measured: "Measured input",
    standard: "Standard part",
    web: "From the web",
    derived: "Calculated value",
    design: "Design choice",
    unknown: "Source not recorded",
    webHelp: "Check this source against the part. You can replace the web value with your own measurement.",
    unconfirmed: (name: string, value: string) => `Hotend did not save ${name} as a measurement of ${value}. Review the version before continuing.`,
    wrongSource: (value: string) => `The part uses ${value}, but the source is still unconfirmed.`,
    calibrated: "From your printer",
    range: (min: string, max: string) => `${min} to ${max}`,
    useMeasurement: "Use my measurement",
    updateEstimate: "Update estimate",
    estimateDraft: (current: string) => `The model still uses ${current}. Updating an estimate rebuilds the part.`,
    change: "Change",
    measureHelp: "You can print with estimates. Fit may vary. Change a value here or enter a measurement if you have one.",
    provenTitle: "Proven by a print",
    // What to measure for a guessed size, by what the requirement behind it is about.
    // Which side of the thing: named in words and drawn on the part, never "this way across".
    side: (axis: 0 | 1 | 2, side: "long" | "short" | null, now: string) =>
      `${axis === 2 ? "its height, bottom to top" : `${side === null ? "the side that runs" : `the ${side} side,`} ${axis === 0 ? "left to right" : "front to back"}`} (${now} now)`,
    ask: {
      inside: (part: string | null, side: string | null) =>
        side === null
          ? `Use the largest size of the item that goes inside ${part ? `the ${part}` : "the part"}. Hotend adds the wall around it.`
          : `For the item inside ${part ? `the ${part}` : "the part"}, use ${side} at its widest. Hotend adds the wall around it.`,
      outside: (part: string | null, side: string | null) =>
        side === null
          ? `Use the available space for ${part ? `the ${part}` : "the part"}. Hotend keeps the outside within it.`
          : `For the space around ${part ? `the ${part}` : "the part"}, use ${side}. Hotend keeps the outside within it.`,
      opening: (part: string | null) =>
        `Use the thickest point of the item that passes through this opening${part ? ` in the ${part}` : ""}.`,
      other: () => "Use the best estimate you have. Only mark it as measured if you measured it.",
    },
    moreThanZero: "A measurement is more than 0.",
    notApplied: (still: string) => `Not applied: the part is still ${still}. Send it again or ask Hotend why.`,
    sendAgain: "Send again",
    dismiss: "Dismiss",
    outOfRange: (label: string, min: string, max: string, unit: string) =>
      `${label} goes from ${min} to ${rangeEnd(max, unit)}. Ask Hotend if you need more.`,
    /** A typed measurement of a guessed size outside the range Hotend chose for it: a hint,
     *  not a refusal; "Use my measurement" is the way through. (`param set` says the core's
     *  `hotend_core::guesses::range_refusal`.) */
    beyondGuess: (min: string, max: string, unit: string) =>
      `The estimate range is ${min} to ${rangeEnd(max, unit)}. Ask Hotend to widen it or use your measurement.`,
    rebuildFailed: (label: string, value: string, still: string) => `${label} ${value} was not built. Still at ${still}.`,
    openComputer: "Open This computer",
    working: "Hotend is working on this",
    readOnly: (n: number) => `You are looking at v${n}. Go back to the current version to change sizes.`,
    refused: (label: string, value: string, reason: string, still: string) =>
      `${label} ${value} does not build: ${reason} Still at ${still}.`,
    refusedDetails: "Details",
    refusedLess: "Less",
    showAll: (n: number) => `Show all ${n} sizes`,
    showFewer: "Show fewer",
    needsKey: "Add an AI key to record a measurement.",
    measuredMessage: (label: string, value: string) =>
      `I measured ${label}: ${value}. Use this value and mark it as measured.`,
    none: "This model has no sizes to change.",
  },
  // The print verdict of the version's build, or its print summary once a slice of it is
  // current (PROTOCOL.md section 8): the rows come rendered from the core (`verdict_rows`,
  // `summary_rows`); the window keeps only the titles and the status labels.
  printVerdict: {
    title: "Print verdict",
    summaryTitle: "Print summary",
    status: { fact: "Fact", note: "Note", problem: "Problem", question: "Not checked" } as Record<string, string>,
  },
  // What a product is for (the script's `USE`) and the fit class of each pocket for a real
  // thing: word for word the core's `purpose` module, pinned by tests/purpose-shared.test.ts.
  // No need is ever said to be plainly met: at most met as drawn, on a guess.
  purpose: {
    missing: "Hotend has not written down what this part is for.",
    ask: "Write down what this product is for and what it needs.",
    notChecked: " (not checked by Hotend yet)",
    metOnGuess: " (checked as drawn; rests on a guess)",
    printAgrees: (day: string) => ` (checked as drawn; your print of ${day} agrees)`,
    notMet: " (not met as drawn)",
    question: " (not decided yet)",
    noHoldingFit: " (no holding fit in the model)",
    bySpringCuts: " (comes off by the spring cuts)",
    byFrame: " (comes off once the frame is taken off)",
    frameNotChecked: " (the frame's fastening is not checked by Hotend)",
    wayMismatch: (family: string) => ` The brief's way for ${family} is not what was built.`,
    needs: {
      grips: "holds it firmly",
      removable: "comes off by hand",
      moves: "moves",
      carries: "carries a load",
      heat: "takes heat",
    } as Record<string, string>,
    otherNeed: "a need",
    ways: {
      stretch: "grips by stretching",
      spring_cuts: "the lip springs on cuts",
      split_frame: "a frame comes off to let it in",
      none: "no holding fit",
    } as Record<string, string>,
    otherWay: "no holding fit",
    forWhat: (purpose: string | null, kind: string) => (purpose === null ? `For: ${kind}.` : `For: ${purpose} (${kind}).`),
    needList: (list: string) => ` Needs: ${list}.`,
    material: (family: string, way: string, why: string) => ` Material: ${family}, ${way}: ${why}.`,
    noReason: (family: string) => ` The brief gives no reason for ${family}.`,
    basedOn: (hosts: string) => ` Based on: ${hosts} (unconfirmed).`,
    fitsHeading: "Fits",
    fit: (thing: string, fitClass: string | null, meaning: string) =>
      fitClass === null ? `${thing}: ${meaning}.` : `${thing}: ${fitClass}, ${meaning}.`,
    limits: "Shape checks only: grip force, strength, wear and fusing are not computed.",
    useTableHeading: "What it must do",
    caveatsHeading: "Caveats",
    assumptionsHeading: "Assumptions",
    useTableLimits: "Checked means checked on the model, not on a print. None of this stops the print.",
    useTableMore: (count: number) => `and ${String(count)} more`,
  },
  // The design review in the Print review: a second look by the person's own model, on
  // their click, whose doubts never block. The core writes the doubts' lines.
  designReview: {
    heading: "Design review",
    run: "Review the design",
    again: "Review again",
    running: "Reviewing the design… this can take a minute or two.",
    off: "The reviewer is off. You can turn it on in Settings, AI model.",
    offered: (model: string) => `A second look by ${model}. The reviewer receives design text and model images. Cloud providers may charge for each review.`,
    ask: "Ask the assistant about these doubts",
    preview: "This message goes to the assistant when you send it:",
    send: "Send",
    sending: "Sending…",
    sent: "Sent to the assistant.",
    cancel: "Cancel",
  },
  proof: {
    title: "Proof",
    // Never "10 of 15": that reads as five failures. Problems first, then what passes.
    counts: (counts: { problem: number; pass: number; measure: number; note: number }) =>
      [
        counts.problem > 0 ? problems(counts.problem) : null,
        counts.pass > 0 ? `${counts.pass} pass` : null,
        counts.measure > 0 ? estimates(counts.measure) : null,
        counts.note > 0 ? notes(counts.note) : null,
      ]
        .filter((part): part is string => part !== null)
        .join(" · "),
    problems: (n: number) => problems(n),
    passNumber: (n: number) => `${n} pass`,
    rest: (measure: number, note: number) =>
      [measure > 0 ? estimates(measure) : null, note > 0 ? notes(note) : null]
        .filter((part): part is string => part !== null)
        .join(" · "),
    busy: "…",
    groups: { must: "What it must do", fit: "How parts fit", prints: "How it prints" },
    noChecks: "No check results available",
    incomplete: "Checks incomplete",
    incompleteTitle: (name: string) => `Incomplete check · ${name}`,
    solid: { pass: "Solid, in one piece", other: "Not a printable solid", incomplete: "Solid check incomplete" },
    fits: { pass: "Fits the printer", other: "Too big for the printer", incomplete: "Printer size check incomplete" },
    wall: { pass: "Sampled walls meet the minimum", other: "Wall too thin", incomplete: "Wall thickness check incomplete" },
    overhangs: { pass: "Prints without support", other: "Needs support", incomplete: "Overhang check incomplete" },
    bed: { pass: "Sits flat on the bed", other: "Little contact with the bed", incomplete: "Bed contact check incomplete" },
    small: { pass: "No detail too fine", other: "Detail too fine to print", incomplete: "Small feature check incomplete" },
    files: {
      pass: "STEP and 3MF export checks passed",
      other: "STEP or 3MF export check failed",
      incomplete: "Export checks incomplete",
    },
    collide: { pass: "No unintended overlap in this position", other: "Parts overlap in this position", incomplete: "Part collision check incomplete" },
    fitIncomplete: "Part fit check incomplete",
    insertionTitle: (pocket: string) => pocket ? `Check insertion · ${pocket}` : "Check insertion",
    insertionLip: "The model has clearance once seated. Straight insertion is blocked without flex. Test the retaining lip with a fit gauge.",
    insertionFrame: "The model has clearance once seated. Straight insertion is blocked even with the frame off. Check the assembly sequence.",
    card: {
      pass: (card: string) => `${card}: goes together, gaps as drawn`,
      off: (card: string) => `${card}: a gap is off`,
      joint: (card: string) => `${card}: cannot be put together`,
    },
    fitFinding: {
      robustness: "Fits not proven on this printer",
      unverified: "A clearance that nothing verifies",
      declaration: "A declared fit could not be checked",
      undeclared: "A joint made by hand, not checked",
    },
    contract: {
      cavity: (part: string) => `Room inside the ${part}`,
      outer: (part: string) => `Outer size of the ${part}`,
      wall: (part: string) => `Wall of the ${part}`,
      dimension: (part: string) => `A size of the ${part}`,
      fit: (a: string, b: string, card: string | null) =>
        card === null ? `Fit between the ${a} and the ${b}` : `Fit between the ${a} and the ${b} (${card})`,
    },
    guess: {
      met: "Meets the estimated size in CAD. Actual fit may vary.",
      unknown: "Hotend cannot measure this on the part.",
      notChecked: "This estimate is unverified. You can update it in Sizes.",
      fit: "Goes together as drawn. Not proven on this printer.",
    },
    unmet: {
      cavity: "Does not fit as built. Measuring will not fix this; ask Hotend to make room.",
      other: "Not met as built. Measuring will not fix this; ask Hotend to change the part.",
    },
    verdict: {
      cavity: (part: string, free: string, asked: string) => `The ${part} is too small inside: ${free} mm free, ${asked} mm needed`,
      cavityPlain: (part: string) => `The ${part} is too small inside for what it must hold`,
    },
    summary: {
      wallTooThin: (part: string, thinnest: string, least: string) =>
        `A wall of the ${part} is ${thinnest} mm thick. This printer needs ${least} mm.`,
      cavityFits: (size: string, part: string) => `A ${size} block fits inside the ${part}.`,
      cavityTooSmall: (size: string, part: string, free: string | null) =>
        free === null
          ? `A ${size} block does not fit inside the ${part}: something stands in the way.`
          : `A ${size} block does not fit inside the ${part}: something stands in the way, and only about ${free} mm is free.`,
      outerFits: (part: string, size: string) => `The ${part} stays within ${size}.`,
      outerTooBig: (part: string, size: string, is: string | null) =>
        is === null ? `The ${part} is larger than ${size}.` : `The ${part} is ${is}, larger than ${size}.`,
    },
    details: "Details",
    uncalibrated:
      "Hotend uses general values for fits until your printer is calibrated. Print a fit gauge, measure it, and enter what you read in Settings, Calibration.",
    openCalibration: "Open Calibration",
    // The printer was measured after this version was built: the version does not know yet.
    calibratedSince: "Your printer was measured after this version was built. Rebuild it to use the measurements.",
    rebuildWithMeasurements: "Rebuild with the measurements",
    // Built with the measurements, and some fits are still not sure: why, and what helps.
    // `measured` and `general` name what the printer's table says was measured and what was
    // not ("hole sizes", "peg sizes and shrinkage in height"): never more than was measured.
    calibratedPartly: (n: number, measured: string, general: string | null) =>
      `This version uses your printer's measured ${measured}. ${n === 1 ? "1 fit is" : `${n} fits are`} still not sure to work on every print: one gauge print says where that print landed, not how much the printer varies${general === null ? "" : `, and Hotend still uses general values for ${general}`}.`,
    calibratedTitle: (partly: boolean) =>
      partly ? "Fits partly measured on this printer, not yet proven" : "Fits measured on this printer, not yet proven",
    noContract: "Hotend has not written down what this part must do.",
    askContract: "Ask Hotend to add it",
    askContractText: "Write down what this product must do.",
    tellMeasured: "Add a measurement",
    tellMeasuredText: "I measured ",
    fixMessage: (sentence: string) => `Fix this: ${sentence}`,
    skipped: "Not checked",
    status: { ok: "Passes", note: "Note", problem: "Problem", question: "Unverified estimate", skipped: "Not checked", busy: "Checking" },
    noRun: "Add an AI key to ask Hotend.",
    whileRun: "Hotend is working on this",
  },
  // The builder and reviewer cycle in a conversation.
  review: {
    speaker: "Reviewer",
    toDesigner: "Reviewer, to the designer",
    whole: "Show the whole message",
    preparing: "Reviewer: waiting for the exported files to be read back",
    looking: (n: number) => `Reviewer: looking at version ${n}`,
    lookingRound: (n: number, round: number, rounds: number) => `Reviewer: looking at version ${n} (round ${round} of ${rounds})`,
    lastLook: (n: number) => `Reviewer: last look at version ${n}`,
    fixing: (n: number) => `Designer: working on ${n} ${n === 1 ? "doubt" : "doubts"}`,
    stopping: "Stopping the reviewer…",
    stop: "Stop the reviewer",
    stopShort: "Stop",
    ask: "The reviewer is still working. Stop it and send?",
    stopAndSend: "Stop and send",
    wait: "Keep waiting",
  },
  chats: {
    label: "Chats",
    fold: "Hide the chats",
    unfold: "Show the chats",
    fromVersion: (n: number) => `from version ${n}`,
    working: "Hotend is working in this chat",
    unread: "New answer",
    showArchived: "Show archived",
    archived: "Archived",
    shown: (name: string) => `Chat: ${name}`,
    busy: "Hotend is working in another chat of this project. Wait for it to finish, or stop it there.",
    newChat: "New chat",
    newChatFrom: "New chat from this version",
    startFrom: "Start from",
    startFromVersion: (n: number) => `v${n}`,
    nameLabel: "Name (optional)",
    start: "Start the chat",
    cancel: "Cancel",
    actions: (name: string) => `Chat actions: ${name}`,
    rename: "Rename",
    renameLabel: "New name",
    save: "Save",
    archive: "Archive",
    bringBack: "Bring back",
    archivedLine: "This chat is archived: you can read it, not change it.",
    archivedLocked: "This chat is archived.",
    offLine: "This version is not in this chat's versions.",
    allVersions: "All versions",
    lineOnly: "This chat's versions",
  },
  rail: {
    label: "Versions",
    sameProof: (counts: string) => `Same proof: ${counts}.`,
    partSize: (part: string) => `${part} · size`,
    partWeight: (part: string) => `${part} · weight if solid`,
    dotName: (n: number, how: string) => `Version ${n}, ${how}`,
    dotWritten: "written by Hotend",
    dotFeatureEdit: "features edited",
    added: "Added",
    removed: "Removed",
    partVolume: (part: string) => `${part} · solid volume`,
    moved: "Position changed",
    shape: "Surface changed",
    before: (version: number) => `Before · v${version}`,
    after: (version: number) => `After · v${version}`,
    compare: "Compare shapes in the 3D view",
    dotSize: "one size changed",
    dotProblems: (n: number) => `has ${problems(n)}`,
    lookAt: (n: number) => `Look at v${n}`,
    otherChat: "in another chat",
    use: (n: number) => `Use v${n}`,
    current: "The current version",
    proofCount: (counts: string) => `Proof: ${counts}`,
    collapsed: (n: number) => `+${n - 1}`,
    collapsedHint: (n: number) => (n - 1 === 1 ? "1 earlier value of the same size" : `${n - 1} earlier values of the same size`),
    collapsedName: (n: number) => `the last of ${n} changes to one size`,
    newer: "newer than the current version",
    onStage: "on the stage",
    first: "The first version.",
  },
  // Named versions beside the version rail: made, exported and gone back to by the maker.
  snapshots: {
    label: "Snapshots",
    open: (n: number) => (n === 0 ? "Snapshots" : `Snapshots (${n})`),
    none: "No snapshots yet. A snapshot keeps a version by a name you give it, so you can export it or go back to it later.",
    notAvailable: "Snapshots are not available in this window yet. Make them on the command line: hotend snapshot create <name>.",
    take: "Snapshot",
    takeTitle: (version: number) => `Snapshot of v${version}`,
    name: "Name",
    namePlaceholder: "For example: Lid fits",
    nameHint: (max: number) => `One line, up to ${max} characters.`,
    save: "Save snapshot",
    saving: "Saving…",
    cancel: "Cancel",
    version: (n: number) => `v${n}`,
    printed: "Printed",
    printedHint: "The version had been printed when the snapshot was made: the exact sliced file is kept with it.",
    exportButton: "Export…",
    exportTitle: "Save snapshot files",
    exporting: "Exporting…",
    restore: "Go back to it",
    restoreHint: (n: number) => `Makes v${n} the current version again. Later versions stay.`,
    current: "Current",
    remove: "Delete name",
    removeHint: "Removes the name only. The version and its files stay.",
    removeSure: "Delete the name?",
    keep: "Keep",
    exported: (name: string) => `Exported “${name}” into this folder:`,
    files: (n: number) => (n === 1 ? "1 file" : `${n} files`),
    fileKind: { step: "STEP", "3mf": "3MF", printed: "Printed file", manifest: "snapshot.json" } as Record<string, string>,
    fileSource: { copied: "copied", exported: "exported", written: "written" } as Record<string, string>,
    sources: (copied: number, exported: number) => `${copied} copied as stored, ${exported} made now`,
    printedMissing: "The printed file of this snapshot was not found anywhere. The model files and snapshot.json were saved.",
    invalid: {
      empty: "Give the snapshot a name.",
      long: (max: number) => `A snapshot name has at most ${max} characters.`,
      plain: "A snapshot name is one plain line: no line breaks, tabs or invisible characters.",
      taken: "This project already has a snapshot with that name.",
    },
  },
  prepare: {
    // The core names its stand-in a "fake slicer"; the window's word is stand-in (11).
    standInName: "Hotend's stand-in slicer",
    measureInDesign: "Edit estimates in Design",
    useEstimates: "You can slice with these estimates. Actual fit may vary.",
    inspectInDesign: "Review in Design",
    plate: (n: number, of: number) => `Plate ${n} of ${of}`,
    plateButton: (n: number) => `Show plate ${n}`,
    copies: (part: string) => `Copies of ${part}`,
    turn: "Turn…",
    turnTitle: (part: string) => `How should the ${part} lie on the plate?`,
    copiesLabel: "Copies",
    recommended: "Recommended",
    // A way of lying, by the direction of the part that points up.
    ways: {
      "+z": "As modelled",
      "-z": "Upside down",
      "+x": "On its left side",
      "-x": "On its right side",
      "+y": "On its front",
      "-y": "On its back",
    } as Record<string, string>,
    support: {
      none: "No support needed",
      little: "Almost no support",
      some: "Needs some support",
      much: "Needs a lot of support",
    },
    supportUnder: (areaText: string) => `support under ${areaText}`,
    // The piece's own warning, in words a maker can picture.
    hangs: (faces: number, areaText: string) =>
      faces === 1
        ? `1 face hangs in the air (about ${areaText}) and needs support.`
        : `${faces} faces hang in the air (about ${areaText}) and need support.`,
    supports: {
      label: "Supports",
      none: "None needed",
      needed: (areaText: string) => `Needed under about ${areaText}`,
      standIn: "The stand-in slicer does not make supports.",
      real: "Hotend cannot see whether the slicer added them. Look at its preview before you print.",
    },
    onBed: (areaText: string) => `${areaText} on the bed`,
    tall: (height: string) => `${height} tall`,
    doesNotFit: "Does not fit",
    material: "Material",
    mainNozzle: "main nozzle",
    changeInSettings: "Change in Settings",
    slice: "Slice",
    quality: "Quality",
    qualities: [
      { value: "demo-0.20mm", label: "Standard · 0.20 mm" },
      { value: "demo-0.12mm", label: "Fine · 0.12 mm" },
    ],
    notSliced: "Not sliced yet.",
    changed: "Changed since this slice.",
    previewsOutdated: "Sliced before Hotend drew plate previews. Slice again to hand it to Bambu Connect.",
    notStated: "not stated by the slicer",
    testPiece: (label: string, part: string) => `Test piece: only the ${lowerFirst(label)} region of '${part}', not the whole part.`,
    otherPieces: "Other test pieces",
    testIt: "Test first",
    layers: (n: number) => count(n, "layer", "layers"),
    opens: "Prepare opens when the part has no problems.",
    nothing: "There is no part to lay out yet.",
    layingOut: "Laying out the plate…",
    standInTag: "Stand-in slicer",
    slicedPlate: (plate: number, of: number) => `Plate ${plate} of ${of} only. The others are sliced one at a time.`,
    tags: {
      fake_slicer: "Rough numbers, and no file a real printer could print.",
      demo_profile: "Generic profile, not tuned for this printer",
      slicer_version: "This slicer version is not fully tested with Hotend",
      reach_unchecked: "The slicer did not confirm the nozzle's reach",
      unverified_printer_facts: "X2D limits not confirmed on a real printer",
    } as Record<string, string>,
    // The slice's plate previews were drawn by Hotend, the default: a quiet line, no tag.
    previewsByHotend: "Plate previews drawn by Hotend.",
    // What the two amber tags mean for the maker, said once under them.
    tagsNote: "Time and weight may be off until Hotend has been tried on a real X2D. Nothing for you to do.",
    sliceFailedPlain: "Slicing failed.",
    sliceFailed: {
      slicer_failed: "Slicing failed.",
      slicer_timeout: "The slicer took too long and was stopped.",
      out_of_reach: "A piece lies outside the nozzle's reach.",
      material_not_allowed: "This material cannot be printed on that nozzle.",
      slicer_version_refused: "This slicer version is too old to be run safely.",
      bed_type_not_chosen: "Choose the build plate that is on your printer, then slice again.",
      profile_unusable: "Hotend cannot use the slicer's print profiles.",
    } as Record<string, string>,
    choosePlate: "Choose the build plate",
    checkComputer: "Check this computer",
    turned: (turned: string) => turned.charAt(0).toUpperCase() + turned.slice(1),
  },
  print: {
    review: "Review",
    last: "Last print",
    what: (project: string, version: number, plate: number, of = 1) =>
      of > 1 ? `${project} · v${version}, plate ${plate} of ${of}` : `${project} · v${version}, plate ${plate}`,
    notStated: "not stated",
    timeNotStated: "Time not stated",
    about: (time: string) => `About ${time}`,
    nozzle: (id: number | null) => (id === 0 ? "Auxiliary" : "Main"),
    spool: (unit: number, slot: number) => `AMS ${unit}, slot ${slot}`,
    facts: {
      what: "Print",
      layers: "Layers",
      material: "Material",
      nozzle: "Nozzle",
      spool: "Spool",
      // The confirmation dialog writes these three lines in the same words, and a person
      // compares the two before a print starts (src-tauri/src/confirm.rs checks this file).
      // Change them there and here together, never on one side.
      nozzleUpTo: "Nozzle up to",
      bedUpTo: "Bed up to",
      // Shown only for a file that heats the chamber, as in the dialog.
      chamberUpTo: "Chamber up to",
      // The dialog writes "Plate previews: drawn by Hotend" (PLATE_PREVIEWS_BY_HOTEND in
      // hotend-core): a fact, not a warning.
      platePreviews: "Plate previews",
      drawnByHotend: "drawn by Hotend",
    },
    readFromFile: "Read from the sliced file.",
    placeholder: "This file is a placeholder from the stand-in slicer. It can only run on the simulated printer.",
    morePlates: (n: number) =>
      n === 1 ? "1 more plate to slice and print after this one." : `${n} more plates to slice and print after this one.`,
    sendTo: "Send to",
    simulated: {
      name: "X2D",
      under: "A simulated print. Nothing is made.",
      button: "Start simulated print…",
      // With a linked printer the simulated print is named for what it is.
      practiceName: "Practice run",
      practiceUnder: "A simulated print on a stand-in X2D. Nothing is made and nothing reaches your printer.",
    },
    // The button and the sentences say what happens: the checked file is saved in the
    // hand-off folder and, when this Hotend has a real opener, Bambu Connect is asked to
    // import it (the confirmation dialog says the same, `confirm.rs`). The person then
    // chooses the printer and presses Print in Bambu Connect.
    connect: {
      name: "Bambu Connect",
      under:
        "Hotend saves the checked file in your hand-off folder and asks Bambu Connect to import it. You choose the printer and press Print there; Hotend does not control the print.",
      // What the stand-in opener (development and tests) does: it opens nothing.
      underNoOpener: "Hotend saves the checked file in your hand-off folder. This Hotend does not open Bambu Connect: import the file there.",
      button: "Save and open in Bambu Connect…",
      buttonNoOpener: "Save for Bambu Connect…",
      folder: (where: string) => `Saved to ${where}`,
      settings: "Choose the hand-off folder in Settings",
    },
    // The editable Bambu Studio project ("Open in Bambu Studio"). The core makes it from the
    // plate's checked slice and hands it over only after the shell's own confirmation dialog
    // (`confirm.rs` says the same in its title and button: a save, and the opening of Bambu
    // Studio only where this Hotend opens it). Nothing here says the project was checked.
    project: {
      name: "Bambu Studio project (editable)",
      under: "Hotend makes a Bambu Studio project of this plate with its print settings. You change it and print it from Bambu Studio.",
      // Shown wherever this way is offered. The confirmation dialog ends with the same
      // sentence (src-tauri/src/confirm.rs checks this file).
      outside: "A project opened this way is sliced again by Bambu Studio, so it is outside Hotend's check.",
      standIn: "The stand-in slicer makes no Bambu Studio project.",
      what: (plate: number) =>
        `Hotend makes the project of plate ${plate} with Bambu Studio, then slices the project once on its own to test it. This can take a minute.`,
      make: "Make the project",
      making: "Making the project with Bambu Studio…",
      made: (plate: number) => `Project of plate ${plate} made.`,
      where: "Where it goes",
      studio: {
        name: "Open in Bambu Studio",
        under: "Hotend saves the project in your hand-off folder and asks the system to open it with Bambu Studio.",
        underNoOpener: "Hotend saves the project in your hand-off folder. This Hotend does not open Bambu Studio: open the project there yourself.",
        button: "Save and open in Bambu Studio…",
        buttonNoOpener: "Save for Bambu Studio…",
      },
      folder: {
        name: "Save to a folder",
        under: "Hotend saves the project in a folder you choose. Nothing is opened.",
        button: "Save project…",
      },
      pickTitle: "Choose a folder for the Bambu Studio project",
      goesTo: (where: string) => `It goes to ${where}`,
      fileName: (name: string) => `File name: ${name}`,
      notConfirmed: "You closed the dialog without saving. Nothing was saved.",
      saved: "The project was saved:",
      opened: "Bambu Studio was asked to open it.",
      notOpened: "Bambu Studio was not opened. Open the project in Bambu Studio yourself.",
      nothingOpened: "Nothing was opened.",
      again: "Save it again",
    },
    // Numbers of the version taken from a web page that nobody has confirmed, as the
    // confirmation dialog lists them ("From the web: ... (from host, not confirmed)").
    web: {
      title: "Numbers from the web, not confirmed",
      // The unit as people write it: "°" for degrees, no word for a count or a ratio.
      line: (label: string, value: string, unit: string, host: string) =>
        `${label} ${unit === "deg" || unit === "°" ? `${value}°` : unit === "count" || unit === "ratio" || unit === "" ? value : `${value} ${unit}`} (from ${host}, not confirmed)`,
      more: (n: number) => `and ${n} more not confirmed`,
    },
    folder: {
      name: "A folder or USB drive",
      under: "You carry the file to the printer and start it there.",
      choose: "Choose a folder…",
      button: "Save file…",
      pickTitle: "Choose a folder or USB drive for the sliced file",
      needFolder: "Choose a folder first.",
    },
    standIn: "The stand-in slicer makes no printable file.",
    useStudio: "Use Bambu Studio for a printable file",
    forReal: {
      title: "To print it for real:",
      steps: ["Choose Bambu Studio in Settings, Slicer.", "Slice again.", "Send with Bambu Connect or save to a USB\u00a0drive."],
      button: "Open Settings, Slicer",
    },
    jobVersion: {
      printing: (job: number, now: number) => `Printing v${job}. Your design is now v${now}.`,
      printed: (job: number, now: number) => `This print is of v${job}. Your design is now v${now}.`,
    },
    inUse: "In use",
    stoppedAt: (simulated: boolean, layer: number | null, percent: number | null) => {
      const what = simulated ? "the simulated print" : "the print";
      // Stopped while the printer was still heating: no layer was laid down.
      if (layer === 0) return `You stopped ${what} before its first layer.`;
      if (layer !== null) return `You stopped ${what} at layer ${layer}.`;
      return percent !== null ? `You stopped ${what} at ${percent}\u00a0%.` : `You stopped ${what}.`;
    },
    // The guesses as the confirmation dialog lists them (`hotend_core::guesses`): a guessed
    // size with the fixed ask and the requirement's note; a question with no size behind it.
    testPiece: (label: string, part: string) => `Test piece: only the ${lowerFirst(label)} region of '${part}', not the whole part.`,
    estimateHelp: "Measurements are optional. You can print with these estimates, but actual fit may vary.",
    guess: {
      sized: (words: string, note: string | null) =>
        note ? `Guess: ${words}, use this estimate or adjust it in Sizes. Note: ${note}` : `Guess: ${words}, use this estimate or adjust it in Sizes`,
      asked: (question: string) => `Optional check: ${question}`,
      more: (n: number) => `Guess: and ${n} more`,
    },
    aiNote: "Hotend's note",
    // A guess the person's own report of a print proves (`hotend_core::outcomes::ProvenGuess::line_with`):
    // it rests on that report, with its day and whether it was a test piece. Never "will fit".
    proven: (words: string, testPiece: boolean, day: string) =>
      `Proven by a print: ${words} (your own report of ${testPiece ? "a test piece" : "the whole part"}, ${day})`,
    provenMore: (n: number) => `Proven by a print: and ${n} more`,
    // How a print came out, as the person reports it (PROTOCOL 8.2, "Reports of a print").
    report: {
      title: "How did the print come out?",
      outcomes: {
        fine: "Printed fine",
        defects: "Printed with defects",
        failed: "Failed during the print",
        not_printed: "Not printed",
      } as Record<string, string>,
      defectsTitle: "What went wrong",
      // The closed list of the core (`hotend_core::outcomes::DEFECTS`), in its order and words.
      defects: [
        ["did_not_stick", "did not stick"],
        ["lifted", "a corner or edge lifted off the plate (warping)"],
        ["stringing", "stringing"],
        ["supports", "supports failed or hard to remove"],
        ["layer_shift", "layer shift"],
        ["rough_overhang", "rough overhang"],
        ["wrong_size", "wrong size"],
        ["elephant_foot", "the bottom edge flares out"],
        ["layers_split", "layers separated, or the part broke along its layers"],
        ["gaps", "thin or missing lines"],
        ["other", "other"],
      ] as readonly (readonly [string, string])[],
      rowsTitle: "How each fit and guessed size turned out",
      answers: {
        fits: "Fits",
        too_tight: "Too tight",
        too_loose: "Too loose",
        not_tried: "Not tried",
        yes: "Yes",
        no: "No",
      } as Record<string, string>,
      measured: "Measured",
      words: "In your own words (one line, optional)",
      seenByAssistant:
        "The result and your words are shown to the assistant in this project's chat: they go to the AI provider with your next message. No picture and nothing else leaves this computer.",
      send: "Save the report",
      saving: "Saving…",
      cancel: "Cancel",
      summaryTitle: "Your report",
      correct: "Correct the report",
      yourWords: (words: string) => `Your words: \u201c${words}\u201d`,
      answered: (label: string, answer: string, measured: string | null) =>
        measured ? `${label}: ${answer}, measured ${measured}` : `${label}: ${answer}`,
      measuredOnly: (label: string, measured: string) => `${label}: measured ${measured}`,
      simulated: "On the simulated printer: nothing was printed.",
      followup: (label: string, answer: string) => `${label} was ${answer.toLowerCase()}.`,
      followupHelp: "A measurement or a small test print can help refine the fit.",
      keepTitle: "Keep these sticking settings as proven",
      keepUnder: (printer: string, plate: string, material: string) =>
        `For ${printer}, ${plate}, ${material}. Later plans on these are never less careful than this print.`,
      keepReplaces: (printedOn: string, source: string) => `It replaces the proven settings of ${printedOn} (${source}).`,
      keep: "Keep as proven",
      kept: "Kept as proven.",
      olderTitle: "Earlier prints without a report",
      // How the printer said a followed job ended (`PrintJobDetail.printer_end`): its own
      // words, when it gave any, are its data and stand in quotes.
      printerSays: {
        finished: "The printer reports this job finished.",
        cancelled: "The printer reports this job cancelled.",
        failed: "The printer reports this job failed.",
      } as Record<string, string>,
      printerWords: (words: string) => `The printer\u2019s words: \u201c${words}\u201d`,
      notice: (version: number, ended: string) => `The printer reports v${version} ${ended}. How did it come out?`,
      noticeOpen: "Report",
      noticeDismiss: "Not now",
      older: (version: number, day: string, how: string) => `v${version}, ${day}, ${how}`,
      report: "Report",
      notPrinted: "Not printed",
      how: {
        bambu_connect: "handed to Bambu Connect",
        export_to_folder: "saved to a folder",
        simulated_printer: "on the simulated printer",
      } as Record<string, string>,
      // The fix proposal under a report (`hotend_core::outcomes::FixRequest`): one message,
      // built by Hotend, shown in full before it is sent.
      fix: {
        title: "Ask the assistant for a fix",
        help: "Hotend writes one message with this report and asks for one change in the class of what went wrong. You see it before it is sent.",
        measureFirst: "This fit uses an estimate. You can ask for a fix now or refine it with a measurement or test print.",
        ask: "Ask for a fix",
        preview: "This message goes to the assistant, and with it to your AI provider:",
        send: "Send",
        sending: "Sending…",
        cancel: "Cancel",
        sent: "Sent. The assistant's answer is in the chat; a new version names this report in its print review.",
        asked: (n: number) => (n === 1 ? "You already asked for a fix of this report once. Asking again sends it again." : `You already asked for a fix of this report ${n} times. Asking again sends it again.`),
      },
    },
    // The person's own pictures of a print, kept with their report (`print_picture_*`).
    pictures: {
      title: "Your pictures of the print",
      add: "Add a picture",
      adding: "Adding…",
      remove: "Remove",
      removeOne: (n: number) => `Remove picture ${n}`,
      alt: (n: number) => `Your picture ${n} of the print`,
      full: "A report keeps three pictures. Remove one to add another.",
      stays: "Pictures stay on this computer with the report. One is sent only if you use it in a chat.",
      useInChat: "Use in chat",
      useOneInChat: (n: number) => `Use picture ${n} in the chat`,
      inChat: "Added to your next message in the chat.",
    },
    // The report of an earlier print a version was made to answer (`PrintReview.answers`).
    answers: (version: number, day: string, outcome: string, defects: string) =>
      `This version answers your report of v${version} (${day}): ${outcome.toLowerCase()}${defects ? `: ${defects}` : ""}.`,
    blocked: {
      gcode_rejected: "Hotend stopped this file before it reached the printer.",
      no_spool: "The job needs a material that no loaded spool matches.",
      slice_changed: "The sliced file has changed since it was made. Slice it again.",
      plan_changed: "The print settings of this plate changed since it was sliced. Slice it again.",
    } as Record<string, string>,
    finding: (line: number, message: string) =>
      line > 0 ? `Line ${line}: ${message}` : message.replace(/^./, (first) => first.toUpperCase()),
    tookTooLong: "That took longer than two minutes, so nothing was started. Review it again.",
    notConfirmed: "You closed the dialog without starting. Nothing was sent.",
    printing: "Printing",
    starting: "Starting",
    sent: "Hotend sent the job. A print counts as started only when the printer says so.",
    left: (time: string) => `About ${time} left`,
    layer: (layer: number, total: number) => `Layer ${layer} of ${total}`,
    bed: (c: number) => `Bed ${Math.round(c)} °C`,
    stop: "Stop",
    stopSure: "Stop for good?",
    stopAsk: "Stop for good? Press Stop for good to end the print, or Keep printing.",
    // The window's own line for how a print ended; the core's sentence follows, quieter.
    outcome: {
      cancelled: (simulated: boolean) => (simulated ? "Stopped. Nothing was made." : "Stopped. Nothing more will be printed."),
      failed: () => "The printer stopped.",
      not_started: () => "The printer did not start.",
    } as Record<string, (simulated: boolean) => string>,
    outcomePlain: "This print did not finish.",
    keep: "Keep printing",
    backDesign: "Back to Design",
    mayRun: "The print may still be running.",
    // A handed-off print as the printer reports it over the local network (read-only).
    followed: {
      title: "Printer status",
      notSetUp: "Printer status: not set up.",
      setUp: "Set it up in Settings, Printer",
      notThisJob: "Printer status: not this job.",
      notThisJobDetail: (name: string | null) =>
        name ? `The printer reports another job: ${name}.` : "The printer reports no job Hotend handed off.",
      notFollowing: "Hotend is not listening to the printer.",
      byNameOnly:
        "Matched only by the name Hotend gave this job, without the file's full hash: this print may not be the checked file.",
      follow: "Follow the printer",
      waiting: "Listening. The printer has not reported yet.",
      notAvailable: "Printer status is not available in this window yet.",
      fromPrinter: "From the printer's own reports. Hotend listens and sends the printer nothing.",
      phase: "Phase",
      layer: "Layer",
      layerOf: (layer: number, total: number) => `${layer} of ${total}`,
      progress: "Progress",
      left: "Time left",
      nozzle: (id: number, many: boolean) => (many ? (id === 0 ? "Nozzle (auxiliary)" : id === 1 ? "Nozzle (main)" : `Nozzle ${id}`) : "Nozzle"),
      bed: "Bed",
      chamber: "Chamber",
      temperature: (current: number | null, target: number | null) =>
        current === null ? "not reported" : target ? `${Math.round(current)} °C → ${Math.round(target)} °C` : `${Math.round(current)} °C`,
      problems: "Problems",
      ended: (why: string) => `Hotend stopped listening: ${why}`,
      disconnected: "Not connected to the printer.",
    },
    cannotFollow: "Hotend cannot follow this print.",
    connectAsked: "Bambu Connect was asked to import this file. Choose the printer and press Print there:",
    connectNotOpened: "Bambu Connect was not opened. Import this file in Bambu Connect, choose the printer and press Print:",
    finishedNote: "The simulated print finished. Nothing was made.",
    ams: (unit: number, high: boolean, nozzle: number | null) =>
      // A printer may not say which nozzle a unit feeds: then no nozzle is named.
      `${high ? "AMS HT" : `AMS ${unit}`}${nozzle === null ? "" : ` · ${nozzle === 0 ? "auxiliary nozzle" : "main nozzle"}`}`,
    progress: "Progress of the print",
    empty: "Empty",
    spoolLeft: (percent: number) => `${percent} % left`,
    spoolColour: (hex: string) => `Spool colour ${hex}`,
    spoolNoColour: "Spool colour not stated",
  },
  chip: {
    name: "X2D",
    nothing: "Simulated: no real printer is connected.",
    simulatedJob: "Simulated print: nothing is really made.",
    idle: "Idle",
    printing: (percent: number | null) => (percent === null ? "Printing" : `Printing ${percent} %`),
    line: (percent: number | null, minutes: number | null) =>
      `Printing${percent === null ? "" : ` · ${percent} %`}${minutes === null ? "" : ` · about ${duration(minutes * 60)} left`}`,
    what: (project: string, plate: number) => `${project}, plate ${plate}`,
    go: "Go to the print",
    open: "Printer",
    // A linked printer, from its own reports over the local network.
    connecting: "Connecting to the printer…",
    notConnected: (why: string) => (why ? `Not connected: ${why}` : "Not connected."),
    finished: "Finished",
    // The printer's own last state, not the state of the connection.
    failed: "Connected. The printer says its last print did not finish.",
    problem: (text: string) => `The printer reports: \u201c${text}\u201d`,
    fromPrinter: "From the printer\u2019s own reports. Hotend sends it nothing.",
    noAms: "The printer has not reported an AMS yet.",
  },
} as const;
