// The Proof list and the three counts of the verdict (DESIGN_SPEC 5.1, 5.2), computed
// from the engine's result of one version. The window never judges geometry: a line's
// status is the worst status of the engine's results behind it, and the sentences inside
// a line are the engine's own, kept behind "Details". The titles, the grouping and the
// one sentence a line opens with are the window's, written from the typed numbers of the
// result and never from the engine's prose.
import type { CheckResult, CheckStatus, EngineResult, ParamSpec, PartSummary, ProvenGuess, UseBrief, UseNeed, Value } from "@/lib/core";

import { dimensions, partWords, plain, plainLine as oneLine, sized } from "./format";
import { motionOf, ruleOf, type DimensionRule } from "./formal";
import { sizesOf } from "./sizes";
import { S } from "./strings";

export type ProofGroupId = "must" | "rules" | "fit" | "geometry" | "prints";
export type CheckOutcome = "passed" | "failed" | "unverified" | "review";
export type ProofIcon = "ok" | "note" | "problem" | "question" | "skipped";

/** A failed combined comparison can still verify STEP independently for CAD review. */
type ViewingIssue = "failed" | "unverified";
export type ExportIssue = { message: string; viewingOnly: ViewingIssue | null };

export type ProofEntry = { part: string | null; message: string; status: CheckStatus };

export type ProofLine = {
  /** Stable between versions of one project, so that two results can be compared. */
  key: string;
  group: ProofGroupId;
  title: string;
  status: CheckStatus;
  icon: ProofIcon;
  /** At least one applicable check could not give an answer. */
  incomplete?: boolean;
  /** Room when seated, but no confirmed way past a holding pocket's rim. */
  checkInsertion?: boolean;
  /** STEP passed and the failure belongs to the viewing file alone. */
  viewingOnly?: ViewingIssue;
  /** The engine's equation and range evidence. This is independent of CAD checks. */
  rule?: DimensionRule;
  /** Every guess behind this line is covered by a compatible report. */
  printProven?: boolean;
  /** The window's fixed sentence for a requirement that rests on a guess. */
  fixed: string | null;
  /** What the line found, in the window's words and the result's numbers; null when the title says it all. */
  summary: string | null;
  /** The engine's sentences that explain the status, word for word. */
  entries: ProofEntry[];
  /** Guessed sizes the line rests on, by parameter name. */
  guessed: string[];
  /** A guess with no size behind it: the line asks the maker to tell what they measured. */
  asksMeasurement: boolean;
  /** The question the line asks, readable; absent for a line that asks none. */
  asked?: string;
  /** "Fits not proven on this printer": the window adds what that means for now. */
  uncalibrated: boolean;
  /** How many clearances the engine is not sure of, on a line that says fits are not proven. */
  unsure?: number;
  /** The parts the line names, for "Show me". */
  parts: string[];
  /**
   * A requirement that is not met as built, whatever the number behind it is: a
   * guess that does not hold is a problem, and measuring will not make room.
   */
  unmet: boolean;
  /** The line as the verdict says it, a sentence of its own; null where the title does. */
  verdict: string | null;
  /** Where on the part the fault is, for "Show me": a point and the measurement there. */
  spot: ProofSpot | null;
  /** The script declares no `USE`: the line offers to ask Hotend to write it down. */
  asksUse?: boolean;
};

export type ProofSpot = { part: string; at: [number, number, number]; label: string };

/**
 * One guess to measure: a guessed size (`param`, its label and its value with the unit), or
 * a requirement or a device's number with no size behind it (`param` and `value` null, the
 * label is the question's text).
 */
export type ProofGuess = { param: string | null; label: string; value: string | null; line: string | null };

/** How the lines of a list stand, by what the maker has to do about them. */
export type ProofCounts = { problem: number; pass: number; measure: number; note: number };

export type ProofStanding = keyof ProofCounts | "skipped";

/** One line's place in the counts. */
export function standing(line: ProofLine): ProofStanding {
  if (line.status === "skipped") return "skipped";
  if (line.status === "fail" || line.unmet) return "problem";
  if (line.status === "pass") return "pass";
  return line.icon === "question" ? "measure" : "note";
}

function countsOf(lines: readonly ProofLine[]): ProofCounts {
  const counts: ProofCounts = { problem: 0, pass: 0, measure: 0, note: 0 };
  for (const line of lines) {
    const at = standing(line);
    if (at !== "skipped") counts[at] += 1;
  }
  return counts;
}

/** "1 problem · 10 pass · 1 to measure · 3 notes": never a fraction that reads as failures. */
export function countsText(counts: ProofCounts): string {
  return S.proof.counts(counts);
}

export type ProofGroup = {
  id: ProofGroupId;
  title: string;
  lines: ProofLine[];
  passed: number;
  /** Lines that count: every line but the skipped ones. */
  shown: number;
  counts: ProofCounts;
};

export type Proof = {
  groups: ProofGroup[];
  /** Saved build evidence only. Neither result authorizes a slice or a print. */
  design: CheckOutcome;
  printer: CheckOutcome;
  designProblems: number;
  printerOnlyBlock: boolean;
  sharedWall: boolean;
  passed: number;
  shown: number;
  /**
   * The counts of the whole list, as its header says them: the lines by what there is to do
   * about them, but what there is to measure is `toMeasure`, the number the verdict bar says.
   */
  counts: ProofCounts;
  /** All failures and unmet requirements shown in Proof, including the combined file check. */
  problems: number;
  /** Problems a change to the model might fix. A viewing-only failure stays in Proof. */
  actionableProblems: number;
  /** The engine's failures alone: these keep a version out of Prepare. Exported files that
   *  differ are not among them: a slice writes and checks a file of its own. */
  blocking: number;
  /** How many guesses there are to measure: `guesses.length`, each guess once. */
  toMeasure: number;
  notes: number;
  /** Inconclusive checks that need review even though the engine allows preparation. */
  incomplete: ProofLine[];
  /** Labels of the guessed sizes, in the order of `guesses`. */
  guessedLabels: string[];
  /**
   * Every guess the part rests on, each once: first those a requirement rests on, in the
   * contract's order, then the guessed sizes no requirement lists, then what a bought
   * device's data leaves to measure.
   */
  guesses: ProofGuess[];
  /** The first failing line, which the verdict names. */
  firstProblem: ProofLine | null;
  /** The requirements that are not met as built, for the review before a print. */
  unmet: ProofLine[];
  /** The first line that is a note, for "Read it". */
  firstNote: ProofLine | null;
  hasContract: boolean;
};

const RANK: Record<CheckStatus, number> = { fail: 0, warn: 1, pass: 2, skipped: 3 };

/** Inapplicable rows are filtered before grouping. Keep the raw status in Details. */
function incomplete(check: CheckResult): boolean {
  const data = record(check.data);
  if (check.status === "skipped" || data.could_not_run === true) return true;
  // A legacy combined pass has no format table. A partial table cannot prove both files.
  if (check.id === "exported_files" && check.status === "pass") {
    if (data.sha256 !== undefined || (data.could_not_run !== undefined && data.could_not_run !== false)) return true;
    const formats = record(data.formats);
    return data.formats !== undefined && (formats.step !== "pass" || formats.threemf !== "pass");
  }
  return false;
}

function worst(results: readonly CheckResult[]): CheckStatus {
  if (results.some((result) => result.status === "fail")) return "fail";
  if (results.some((result) => result.status === "warn" || incomplete(result))) return "warn";
  return "pass";
}

function record(value: Value | undefined): Record<string, Value> {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? value : {};
}

/** Match the core's whole-model readback. Never infer a STEP pass from a message,
 * an unrelated part, or the absence of a reported mismatch. */
export function exportIssueOf(checks: readonly CheckResult[] = []): ExportIssue | null {
  const rows = checks.filter((row) => row.id === "exported_files");
  const failed = rows.find((row) => row.status === "fail");
  if (!failed) return null;
  const data = record(failed.data);
  const formats = record(data.formats);
  let viewingOnly: ViewingIssue | null = null;
  if (rows.length === 1 && failed.part === null && failed.severity === "error" && data.sha256 === undefined && formats.step === "pass") {
    if (formats.threemf === "fail" && (data.could_not_run === undefined || data.could_not_run === false)) viewingOnly = "failed";
    if (formats.threemf === "unverified" && data.could_not_run === true) viewingOnly = "unverified";
  }
  return { message: failed.message, viewingOnly };
}

function text(value: Value | undefined): string {
  return typeof value === "string" ? value : "";
}

function strings(value: Value | undefined): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

/** `snap_lid` as words: "Snap lid". */
export function cardWords(card: string): string {
  // "Boss" is a workshop word; a maker calls it the post a screw goes into.
  const words = card.replaceAll("_", " ").replace(/\bboss\b/g, "post").trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** `snap_lid_1` is the first snap lid: "Snap lid"; `snap_lid_2` is "Snap lid 2". */
function instanceWords(instance: string, card: string): string {
  const number = /_(\d+)$/.exec(instance)?.[1];
  const words = cardWords(card || instance.replace(/_\d+$/, ""));
  return number === undefined || number === "1" ? words : `${words} ${number}`;
}

/**
 * The engine's sentence made readable for "Details": no back-ticks, no quoted code
 * names, "mm²" for "mm2", "faces" for "face(s)".
 */
export function readable(message: string): string {
  return message
    .replace(/`([^`]*)`/g, (_, name: string) => name.replaceAll("_", " "))
    .replace(/'([A-Za-z0-9_.]+)'/g, (_, name: string) => name.replace(/[_.]+/g, " ").trim())
    .replace(/\bmm2\b/g, "mm²")
    .replace(/\bmm3\b/g, "mm³")
    .replace(/(\d) x (?=\d)/g, "$1 × ")
    .replace(/\b(\w+)\(s\)/g, "$1s")
    .replace(/\bNOT\b/g, "not");
}

function numbers(value: Value | undefined): number[] {
  return Array.isArray(value) ? value.filter((item): item is number => typeof item === "number") : [];
}

/** The one sentence of a requirement, from its typed numbers; null when they say nothing. */
function contractSummary(kind: string, data: Record<string, Value>, part: string): string | null {
  const size = numbers(data.size);
  const met = data.met === true ? true : data.met === false ? false : null;
  if (kind === "cavity_min" && size.length === 3 && met !== null) {
    if (met) return S.proof.summary.cavityFits(dimensions(size), part);
    return S.proof.summary.cavityTooSmall(dimensions(size), part, shortfall(data)?.free ?? null);
  }
  if (kind === "outer_max" && size.length === 3 && met !== null) {
    const box = numbers(data.bounding_box);
    return met
      ? S.proof.summary.outerFits(part, dimensions(size))
      : S.proof.summary.outerTooBig(part, dimensions(size), box.length === 3 ? dimensions(box) : null);
  }
  if (kind === "wall_min" && met === false) return wallSummary(data, part);
  return null;
}

/** "A wall of the box is 0.6 mm thick. This printer needs 0.8 mm.", from the typed numbers. */
function wallSummary(data: Record<string, Value>, part: string): string | null {
  const thinnest = data.thinnest;
  const least = typeof data.value === "number" ? data.value : data.min_wall;
  if (typeof thinnest !== "number" || typeof least !== "number") return null;
  const sentence = data.requirement_kind === "wall_min" ? S.proof.summary.wallRequirement : S.proof.summary.wallTooThin;
  return sentence(part, plain(thinnest, 2), plain(least, 2));
}

/** The space that is free and the space that is asked for, on the axes that fall short. */
function shortfall(data: Record<string, Value>): { free: string; asked: string } | null {
  const size = numbers(data.size);
  const most = record(data.fits_at_most);
  const short = ["x", "y", "z"]
    .map((axis, index) => ({ at: most[axis], asked: size[index] ?? 0 }))
    .filter((entry): entry is { at: number; asked: number } => typeof entry.at === "number" && entry.at > 0 && entry.at < entry.asked);
  if (short.length === 0) return null;
  return {
    free: short.map((entry) => plain(entry.at, 0)).join(" × "),
    asked: short.map((entry) => plain(entry.asked, 0)).join(" × "),
  };
}

/** Where the thinnest wall is, when the result says so. */
function spotOf(result: CheckResult | undefined, part: string | null): ProofSpot | null {
  if (!result || part === null) return null;
  const data = record(result.data);
  const at = numbers(data.thinnest_at);
  const thinnest = data.thinnest;
  if (at.length !== 3 || typeof thinnest !== "number") return null;
  return { part, at: [at[0] ?? 0, at[1] ?? 0, at[2] ?? 0], label: `${plain(thinnest, 2)} mm` };
}

/** The engine's sentence, whole, as the last resort of a line that has to say what is wrong. */
function engineSentence(message: string): string {
  const sentence = /^.*?[.!?](?=\s|$)/.exec(readable(message))?.[0] ?? readable(message);
  return sentence.replace(/^Requirement .+? \([a-z]+\) is not met: (.)/i, (_, first: string) => first.toUpperCase());
}

function firstSentence(message: string, limit = 60): string {
  const sentence = /^.*?[.!?](?=\s|$)/.exec(message)?.[0] ?? message;
  const trimmed = sentence.replace(/[.!?]$/, "");
  return trimmed.length <= limit ? trimmed : `${trimmed.slice(0, limit - 1).trimEnd()}…`;
}

function entriesOf(results: readonly CheckResult[], status: CheckStatus): ProofEntry[] {
  // Preserve inconclusive results even when another part has a known failure.
  const explaining = results.filter((r) => status === "pass" || r.status === status || incomplete(r));
  return explaining.map((r) => ({ part: r.part, message: r.message, status: r.status }));
}

function partsOf(results: readonly CheckResult[], status: CheckStatus): string[] {
  const named = results
    .filter((r) => status === "pass" || r.status === status || incomplete(r))
    .flatMap((r) => (r.part === null ? strings(record(r.data).parts) : [r.part]));
  return [...new Set(named)];
}

function iconOf(status: CheckStatus): ProofIcon {
  if (status === "fail") return "problem";
  if (status === "warn") return "note";
  return status === "pass" ? "ok" : "skipped";
}

type LineTitles = { pass: string; other: string; incomplete: string; warning?: string };

function plainLine(key: string, group: ProofGroupId, results: readonly CheckResult[], titles: LineTitles): ProofLine {
  const status = worst(results);
  const failing = status === "fail" ? results.filter((r) => r.status === "fail") : [];
  const measuredFailure = failing.find((r) => !incomplete(r));
  const first = measuredFailure ?? failing[0];
  const unchecked = results.some(incomplete);
  const finding = status === "warn" ? (titles.warning ?? titles.other) : titles.other;
  const wall = first && first.id === "min_wall" && first.part !== null ? wallSummary(record(first.data), partWords(first.part)) : null;
  return {
    key,
    group,
    title: status === "pass" ? titles.pass : unchecked && !measuredFailure ? titles.incomplete : finding,
    incomplete: unchecked,
    status,
    icon: iconOf(status),
    fixed: null,
    // A failing line always opens with one plain sentence.
    summary: wall ?? (first ? engineSentence(first.message) : null),
    unmet: false,
    verdict: null,
    spot: spotOf(first, first?.part ?? null),
    entries: entriesOf(results, status),
    guessed: [],
    asksMeasurement: false,
    uncalibrated: false,
    parts: partsOf(results, status),
  };
}

const SOLIDS = ["valid_solid", "manifold", "single_solid_per_part"];

/** Only offer a copy for one verified solid with a measured build-volume failure.
 * The core rechecks the saved source and validates the split independently. */
export function canSplitForPrint(result: EngineResult | undefined): boolean {
  if (result?.status !== "check_error" || result.error || result.parts?.length !== 1) return false;
  const [part] = result.parts;
  if (!part || part.solids !== 1 || !part.is_valid || !part.is_manifold || !(part.volume > 0)) return false;
  const checks = result.checks ?? [];
  const failures = checks.filter((row) => row.status === "fail");
  return failures.some((row) => row.severity === "error") &&
    failures.every((row) => row.id === "fits_build_volume" && row.part === part.name && !incomplete(row)) &&
    SOLIDS.every((id) => checks.some((row) => row.id === id && row.part === part.name && row.status === "pass" && !incomplete(row)));
}

const GEOMETRY_LINES = [
  { key: "solid", ids: SOLIDS, titles: S.proof.solid },
  { key: "exported_files", ids: ["exported_files"], titles: S.proof.files },
];

const PRINT_LINES = [
  { key: "fits_build_volume", ids: ["fits_build_volume"], titles: S.proof.fits },
  { key: "min_wall", ids: ["min_wall"], titles: S.proof.wall },
  { key: "overhangs", ids: ["overhangs"], titles: S.proof.overhangs },
  { key: "bed_contact", ids: ["bed_contact"], titles: S.proof.bed },
  { key: "small_features", ids: ["small_features"], titles: S.proof.small },
];

const PRINTER_IDS = PRINT_LINES.flatMap((line) => line.ids);
const KNOWN = new Set([
  ...GEOMETRY_LINES.flatMap((line) => line.ids),
  ...PRINTER_IDS,
  "parts_do_not_intersect",
  "fit_pairs",
  "contract",
]);

/** Assess raw rows before folding duplicate wall measurements into one problem.
 * A crashed check may block preparation, but says nothing about the measured part. */
function checkOutcome(
  checks: readonly CheckResult[],
  parts: readonly PartSummary[],
  perPart: readonly string[],
  unresolved: boolean,
): CheckOutcome {
  const recorded = new Set<string>();
  let outcome: CheckOutcome = unresolved || parts.length === 0 ? "unverified" : "passed";
  for (const row of checks) {
    const data = record(row.data);
    if (incomplete(row)) outcome = "unverified";
    else if (row.status === "fail" || (row.id === "contract" && data.met === false)) return "failed";
    else if (data.not_checkable === true) outcome = "unverified";
    else if (row.status === "warn" && outcome === "passed") outcome = "review";
    if (row.part !== null) recorded.add(`${row.id}:${row.part}`);
  }
  for (const part of parts) {
    if (perPart.some((id) => !recorded.has(`${id}:${part.name}`))) return "unverified";
  }
  return outcome;
}

function contractLine(result: CheckResult, specs: Record<string, ParamSpec>): ProofLine {
  const data = record(result.data);
  const requirement = text(data.requirement) || result.message;
  const kind = text(data.requirement_kind);
  const parts = strings(data.parts);
  const first = partWords(parts[0] ?? result.part ?? "part");
  const second = partWords(parts[1] ?? "part");
  const cards = Array.isArray(data.cards) ? data.cards.map(record) : [];
  const card = text(cards[0]?.instance).replace(/_\d+$/, "");
  const question = data.question === null || data.question === undefined ? null : record(data.question);
  const guessed = question
    ? strings(question.guessed_params).filter((name) => name in specs)
    : [];
  // A size the engine cannot find on the part is called by the size's own name.
  const sizeLabel = guessed.length === 1 ? (specs[guessed[0] ?? ""]?.label ?? null) : null;
  const title =
    kind === "cavity_min"
      ? S.proof.contract.cavity(first)
      : kind === "outer_max"
        ? S.proof.contract.outer(first)
        : kind === "wall_min"
          ? S.proof.contract.wall(first)
          : kind === "dimension"
            ? (sizeLabel ?? S.proof.contract.dimension(first))
            : kind === "fit"
              ? S.proof.contract.fit(first, second, card ? cardWords(card).toLowerCase() : null)
              : firstSentence(readable(result.message));
  const status = worst([result]);
  const unchecked = incomplete(result);
  let icon = iconOf(status);
  let fixed: string | null = null;
  let asksMeasurement = false;
  // Not met is not met, whoever the number came from: measuring the thing will not
  // make the part larger.
  const unmet = data.met === false && result.status !== "fail" && result.status !== "skipped";
  const short = kind === "cavity_min" && data.met === false ? shortfall(data) : null;
  // What the person is asked, in Hotend's words: what to measure, and from where.
  const asked = question ? readable(text(question.text).trim()) : "";
  if (unmet) {
    icon = "problem";
    fixed = kind === "cavity_min" ? S.proof.unmet.cavity : S.proof.unmet.other;
  } else if (question && result.status !== "fail") {
    // A fit drawn with the printer's guessed clearances goes together as drawn: a note. A
    // guess Hotend cannot check is never a note: it is the person's to measure.
    if (guessed.length === 0 && kind === "fit" && data.not_checkable !== true) {
      icon = "note";
      fixed = S.proof.guess.fit;
    } else {
      icon = "question";
      // The fixed sentences stand in only where the engine gave no question text.
      fixed =
        data.met === true
          ? asked
            ? `${S.proof.guess.met} ${asked}`
            : S.proof.guess.met
          : asked || (guessed.length > 0 ? S.proof.guess.notChecked : S.proof.guess.unknown);
      asksMeasurement = guessed.length === 0;
    }
  }
  return {
    key: `contract:${requirement}`,
    group: "must",
    title: unchecked ? S.proof.incompleteTitle(title) : title,
    incomplete: unchecked,
    status,
    icon,
    fixed,
    summary: unchecked
      ? engineSentence(result.message)
      : contractSummary(kind, data, first) ?? (result.status === "fail" || unmet ? engineSentence(result.message) : null),
    entries: [{ part: null, message: result.message, status: result.status }],
    guessed,
    asksMeasurement,
    ...(asked ? { asked } : {}),
    uncalibrated: false,
    parts,
    unmet,
    verdict:
      data.met === false && kind === "cavity_min"
        ? short
          ? S.proof.verdict.cavity(first, short.free, short.asked)
          : S.proof.verdict.cavityPlain(first)
        : null,
    spot: result.status === "fail" ? spotOf(result, parts[0] ?? result.part) : null,
  };
}

function fitLines(results: readonly CheckResult[]): ProofLine[] {
  const lines: ProofLine[] = [];
  const instances = new Map<string, CheckResult[]>();
  const others: CheckResult[] = [];
  for (const result of results) {
    const instance = text(record(result.data).instance);
    if (instance) instances.set(instance, [...(instances.get(instance) ?? []), result]);
    else others.push(result);
  }
  for (const [instance, group] of instances) {
    const name = instanceWords(instance, text(record(group[0]?.data).card));
    const joints = group.filter((r) => record(r.data).kind === "joint");
    const jointFails = joints.some((r) => r.status === "fail" && !incomplete(r));
    const line = plainLine(`fit:${instance}`, "fit", group, {
      pass: S.proof.card.pass(name),
      other: jointFails ? S.proof.card.joint(name) : S.proof.card.off(name),
      incomplete: S.proof.incompleteTitle(name),
    });
    // A passing card shows how it goes together. Its title sums up the clearances.
    if (line.status === "pass") line.entries = entriesOf(joints.length > 0 ? joints : group.slice(0, 1), "pass");
    lines.push(line);
  }
  others.forEach((result, index) => {
    const kind = text(record(result.data).kind);
    const title =
      result.status === "pass" || result.status === "skipped"
        ? firstSentence(readable(result.message))
        : kind === "robustness"
          ? S.proof.fitFinding.robustness
          : kind === "unverified"
            ? S.proof.fitFinding.unverified
            : kind === "declaration"
              ? S.proof.fitFinding.declaration
              : kind === "undeclared"
                ? S.proof.fitFinding.undeclared
                : firstSentence(readable(result.message));
    lines.push({
      ...plainLine(`fit:${kind || "other"}:${index}`, "fit", [result], { pass: title, other: title, incomplete: S.proof.fitIncomplete }),
      uncalibrated: kind === "robustness" && result.status !== "pass",
      ...(kind === "robustness" && Array.isArray(record(result.data).unproven)
        ? { unsure: (record(result.data).unproven as unknown[]).length }
        : {}),
    });
  });
  return lines;
}

/**
 * The pocket sweep is rigid. A retaining lip can obstruct it deliberately.
 * Match use_contract._way_out: checked springs or stretch answer the question,
 * and the sweep for a split frame already excludes the removable parts.
 * A verified device outline or a good seated clearance only answers size.
 */
function insertionLine(check: CheckResult, key: string): ProofLine | null {
  const data = record(check.data);
  if (
    check.status !== "warn" || incomplete(check) || data.kind !== "pocket" || data.fit_class !== "hold" ||
    data.clearance_proven !== true || data.path_clear !== false || data.proven === true || data.verified === true ||
    data.goes_on === true || text(data.goes_on).trim()
  ) return null;
  const held = record(data.held);
  const bound = record(held.bound);
  if ((held.way === "spring_cuts" || held.way === "stretch") && (bound.ok === true || bound.state === "passes")) return null;

  const pocket = oneLine(partWords(text(data.pocket) || text(data.reference)), 40);
  const title = S.proof.insertionTitle(pocket);
  return {
    ...plainLine(key, "fit", [check], { pass: title, other: title, incomplete: S.proof.fitIncomplete }),
    checkInsertion: true,
    summary: held.way === "split_frame" ? S.proof.insertionFrame : S.proof.insertionLip,
  };
}

/**
 * A bought device's numbers that nobody verified (`reference_fit`, `data.kind` provenance):
 * one "?" line per question its data asks, to measure, never a note. Null for any other
 * result, which keeps its plain line.
 */
function deviceQuestionLines(result: CheckResult): ProofLine[] | null {
  const data = record(result.data);
  if (result.status !== "warn" || text(data.kind) !== "provenance" || !Array.isArray(data.questions)) return null;
  const asked = data.questions.map(record).filter((question) => text(question.text).trim() !== "");
  if (asked.length === 0) return null;
  return asked.map((question, index) => ({
    key: `device:${text(question.requirement) || String(index)}`,
    group: "fit",
    title: readable(text(question.text).trim()),
    status: "warn",
    icon: "question",
    fixed: null,
    summary: null,
    // The engine's sentence says how many numbers are not verified, once.
    entries: index === 0 ? [{ part: null, message: result.message, status: result.status }] : [],
    guessed: [],
    asksMeasurement: true,
    uncalibrated: false,
    parts: [],
    unmet: false,
    verdict: null,
    spot: null,
  }));
}

/** Failures first, then what is not met, then the rest by status. */
function order(line: ProofLine): number {
  if (line.status === "fail") return 0;
  return line.unmet ? 1 : RANK[line.status] + 1;
}

function sorted(lines: ProofLine[]): ProofLine[] {
  return lines
    .map((line, index) => ({ line, index }))
    .sort((a, b) => order(a.line) - order(b.line) || a.index - b.index)
    .map(({ line }) => line);
}

/** The longest text of a brief, in characters: the core's `USE_TEXT_CHARS`. */
export const USE_TEXT_CHARS = 120;

/** Outside text as quoted data (the core's `purpose::quoted`): one plain line, cut, inside
 *  double quotes, with every double quote in it turned into a single one. */
function quoted(text: string): string {
  return `"${oneLine(text, USE_TEXT_CHARS).replaceAll('"', "'")}"`;
}

/**
 * The day of the report that proves the guess a need's check rests on (the core's
 * `proven_day`): a need met on a guess by a contract row (`by` `contract:<id>`) whose
 * requirement a proven guess rests on; null otherwise.
 */
function provenDay(need: UseNeed, proven: readonly ProvenGuess[]): string | null {
  if (need.state !== "met_on_guess") return null;
  const by = need.by ?? "";
  if (!by.startsWith("contract:")) return null;
  const requirement = by.slice("contract:".length);
  return proven.find((entry) => (entry.guess.requirement ?? null) === requirement)?.day ?? null;
}

/** What follows a need in the use line: how far its check read it (the core's `state_words`);
 *  `day` is the day of a person's own report of a print that proves the guess it rests on. */
function stateWords(need: UseNeed, day: string | null): string {
  const P = S.purpose;
  const by = need.by ?? "";
  switch (need.state) {
    case "met_on_guess":
      if (day !== null) return P.printAgrees(oneLine(day, 10));
      if (need.need === "removable" && by.endsWith("/spring_cuts")) return P.metOnGuess + P.bySpringCuts;
      if (need.need === "removable" && by.endsWith("/split_frame")) return P.metOnGuess + P.byFrame;
      return P.metOnGuess;
    case "not_met":
      return P.notMet;
    case "question":
      return P.question;
    case "no_check":
      return need.need === "grips" ? P.noHoldingFit : P.notChecked;
    default:
      return P.notChecked;
  }
}

/**
 * The use line of a brief, word for word the core's (`hotend_core::purpose::use_line`, pinned
 * by tests/purpose-shared.test.ts): what it is for, each need with how far a check read it,
 * how it holds in the build's material, and the pages it rests on. A need met on a guess that
 * `proven` (the version's guesses a person's own report of a print proves) holds says that
 * print agrees (the core's `use_line_with`).
 */
export function briefLine(brief: UseBrief, proven: readonly ProvenGuess[] = []): string {
  const P = S.purpose;
  let out = P.forWhat(brief.purpose === null ? null : quoted(brief.purpose), brief.kind);
  const unfastened = (brief.frame_fastening ?? null) !== null;
  const framedName = unfastened ? ["removable", "grips"].find((name) => brief.needs.some((need) => need.need === name)) : undefined;
  if (brief.needs.length > 0) {
    out += P.needList(
      brief.needs
        .map((need) => {
          const frame = need.need === framedName ? P.frameNotChecked : "";
          return `${P.needs[need.need] ?? P.otherNeed}${stateWords(need, provenDay(need, proven))}${frame}`;
        })
        .join(", "),
    );
  }
  if (brief.family !== null) {
    if (brief.material !== null) {
      const frame = unfastened && framedName === undefined ? P.frameNotChecked : "";
      out += P.material(brief.family, (P.ways[brief.material.way] ?? P.otherWay) + frame, quoted(brief.material.why));
      const built = brief.built ?? null;
      if (built !== null && built !== brief.material.way) out += P.wayMismatch(brief.family);
    } else if (brief.families.length > 0) {
      out += P.noReason(brief.family);
    }
  }
  const hosts = brief.hosts ?? [];
  if (hosts.length > 0) out += P.basedOn(hosts.join(", "));
  return out;
}

/** Only attribute the complete fit to a print when every guessed size has
 * compatible evidence. Keep individual proofs for Sizes. Mirrors purpose::use_proofs. */
function proofsForBrief(result: EngineResult, proven: readonly ProvenGuess[]): readonly ProvenGuess[] {
  return proven.filter((entry) => {
    const requirement = entry.guess.requirement;
    if (!requirement) return true;
    return (result.questions ?? []).every((question) =>
      question.requirement !== requirement ||
      question.guessed_params.every((name) => {
        const spec = result.param_specs?.[name];
        if (spec && spec.provenance !== "guessed") return true;
        return proven.some((other) =>
          other.guess.name === name && other.version === entry.version && other.day === entry.day &&
          (other.test_piece ?? null) === (entry.test_piece ?? null) && other.delivery === entry.delivery,
        );
      }),
    );
  });
}

/**
 * The line at the top of "Must do" about what the product is for: the use line, or that
 * Hotend has not written it down. A note that is never counted (`skipped`), with or without
 * a brief: nothing checks a need yet, and an old project keeps its verdict.
 */
function briefProofLine(result: EngineResult, proven: readonly ProvenGuess[]): ProofLine {
  const brief = result.use_brief ?? null;
  return {
    key: "use",
    group: "must",
    title: brief === null ? S.purpose.missing : briefLine(brief, proofsForBrief(result, proven)),
    status: "skipped",
    icon: "note",
    fixed: brief === null ? null : S.purpose.limits,
    summary: null,
    entries: [],
    guessed: [],
    asksMeasurement: false,
    uncalibrated: false,
    parts: [],
    unmet: false,
    verdict: null,
    spot: null,
    ...(brief === null ? { asksUse: true } : {}),
  };
}

function group(id: ProofGroupId, title: string, lines: ProofLine[], top: ProofLine[] = []): ProofGroup {
  const counted = lines.filter((line) => line.status !== "skipped");
  return {
    id,
    title,
    lines: [...top, ...sorted(lines)],
    passed: counted.filter((line) => line.status === "pass").length,
    shown: counted.length,
    counts: countsOf(lines),
  };
}

/**
 * The guesses of a result, each once, in the order they are asked about, the core's order
 * (`hotend_core::guesses`, pinned by `tests/guesses-shared.test.ts`): the requirements in
 * the contract's order, each with the guessed sizes it rests on (or, resting on no size, the
 * requirement's question); then the device's numbers to measure; then the guessed sizes no
 * requirement lists, in the order of Hotend's questions (`sizesOf`).
 */
function guessesOf(result: EngineResult | null | undefined, must: readonly ProofLine[], devices: readonly ProofLine[]): ProofGuess[] {
  const sizes = new Map(sizesOf(result).filter((size) => size.group === "measure").map((size) => [size.name, size]));
  const out: ProofGuess[] = [];
  const seen = new Set<string>();
  const size = (name: string, line: string | null) => {
    const found = sizes.get(name);
    if (!found || seen.has(name)) return;
    seen.add(name);
    out.push({ param: name, label: found.label, value: sized(found.value, found.unit), line });
  };
  for (const line of must) {
    if (line.unmet || line.status !== "warn" || line.icon !== "question") continue;
    if (line.guessed.length > 0) line.guessed.forEach((name) => size(name, line.key));
    else if (line.asksMeasurement) out.push({ param: null, label: line.asked || line.title, value: null, line: line.key });
  }
  // The device's numbers rest on its data as a requirement rests on a guess: before the
  // sizes no requirement lists, as the engine and the core order them.
  for (const line of devices) out.push({ param: null, label: line.title, value: null, line: line.key });
  for (const name of sizes.keys()) size(name, null);
  return out;
}

/**
 * Whether `proven` (a version's `proven`: guesses a person's own report of a print proves)
 * holds `guess`: a guessed size by its name, a question by its requirement, the core's key
 * (`hotend_core::outcomes::is_proven`, pinned by `tests/guesses-shared.test.ts`).
 */
function isProven(guess: ProofGuess, proven: readonly ProvenGuess[]): boolean {
  const requirement = guess.line === null ? null : (guess.line.split(":")[1] ?? null);
  return proven.some((entry) =>
    guess.param !== null
      ? entry.guess.name === guess.param
      : (entry.guess.name ?? null) === null && requirement !== null && entry.guess.requirement === requirement,
  );
}

/**
 * A line that asks for a measurement and whose guesses `proven` all holds: a note that says a
 * print proves it, in the words Sizes uses for a proven size, never a line to measure. Any
 * other line is as it was; one that still rests on a guess no print proves stays a question.
 */
function provenLine(line: ProofLine, proven: readonly ProvenGuess[]): ProofLine {
  if (proven.length === 0 || line.status !== "warn" || line.unmet || line.icon !== "question") return line;
  const rests: ProofGuess[] =
    line.guessed.length > 0
      ? line.guessed.map((name) => ({ param: name, label: name, value: null, line: line.key }))
      : line.asksMeasurement
        ? [{ param: null, label: line.title, value: null, line: line.key }]
        : [];
  if (rests.length === 0 || !rests.every((guess) => isProven(guess, proven))) return line;
  return { ...line, icon: "note", printProven: true, fixed: `${S.sizes.provenTitle}.`, asksMeasurement: false };
}

/** The Proof list of one engine result, without the guesses `proven` holds. */
export function proofOf(result: EngineResult | null | undefined, proven: readonly ProvenGuess[] = []): Proof {
  const parts = result?.parts ?? [];
  // Discard only placeholders for inapplicable checks. Preserve future check IDs as design evidence.
  const checks = (result?.checks ?? []).filter((row) => {
    if (row.status !== "skipped" || record(row.data).could_not_run === true) return true;
    if (row.id === "contract") return text(record(row.data).requirement) !== "";
    if (row.id === "parts_do_not_intersect") return parts.length > 1;
    if (row.id === "fit_pairs") return row.part !== null || Object.keys(record(row.data)).length > 0;
    return row.id !== "parameter_ranges";
  });
  const specs = result?.param_specs ?? {};
  const byId = (ids: readonly string[]) => checks.filter((check) => ids.includes(check.id));

  const contract = byId(["contract"]);
  const must = contract.map((check) => provenLine(contractLine(check, specs), proven));
  const rules: ProofLine[] = [];

  const collide = byId(["parts_do_not_intersect"]);
  const pairs = byId(["fit_pairs"]);
  const fit = [
    ...(collide.length > 0 ? [plainLine("parts_do_not_intersect", "fit", collide, S.proof.collide)] : []),
    ...fitLines(pairs),
  ];

  const viewingOnly = exportIssueOf(checks)?.viewingOnly;
  const geometry = GEOMETRY_LINES.flatMap((line) => {
    const rows = byId(line.ids);
    if (!rows.length) return [];
    const entry = plainLine(line.key, "geometry", rows, line.titles);
    // Keep the combined failure and original diagnostic in Proof and version comparisons.
    if (line.key === "exported_files" && viewingOnly) {
      entry.viewingOnly = viewingOnly;
      entry.title = S.proof.viewing[viewingOnly];
      entry.summary = S.proof.stepScope;
    }
    return [entry];
  });

  // The same wall and the same threshold are one problem. Keep both scopes visible.
  const told = new Set(
    contract
      .filter((check) => check.status === "fail" && !incomplete(check) && record(check.data).requirement_kind === "wall_min")
      .flatMap((check) => {
        const data = record(check.data);
        return [...strings(data.parts), ...(check.part === null ? [] : [check.part])].map((part) => `${part}:${String(data.thinnest)}:${String(data.value)}`);
      }),
  );
  const repeats = (check: CheckResult) => {
    const data = record(check.data);
    return check.id === "min_wall" && check.status === "fail" && !incomplete(check) &&
      typeof data.thinnest === "number" && typeof data.min_wall === "number" &&
      told.has(`${check.part ?? ""}:${String(data.thinnest)}:${String(data.min_wall)}`);
  };
  const prints = PRINT_LINES.flatMap((line) => {
    const all = byId(line.ids);
    const results = all.filter((check) => !repeats(check));
    if (results.length === 0) return [];
    // Folded away entirely when nothing but the repeated failure is wrong.
    if (results.length < all.length && worst(results) === "pass") return [];
    return [plainLine(line.key, "prints", results, line.titles)];
  });
  checks
    .filter((check) => !KNOWN.has(check.id))
    .forEach((check, index) => {
      const key = `other:${check.id}:${index}`;
      if (check.id === "design_laws") {
        const rule = ruleOf(check, specs);
        const title = rule?.name ?? S.rules.missing;
        const line = plainLine(rule?.key ?? key, "rules", [check], { pass: title, other: title, incomplete: S.rules.skipped });
        rules.push(rule ? { ...line, rule, summary: rule.summary } : line);
        return;
      }
      if (check.id === "motion") {
        const motion = motionOf(check);
        const title = motion?.title ?? firstSentence(readable(check.message));
        const line = plainLine(motion?.key ?? key, "fit", [check], { pass: title, other: title, incomplete: S.motion.incomplete });
        fit.push(motion ? { ...line, summary: motion.summary ?? line.summary, parts: motion.parts } : line);
        return;
      }
      if (check.id === "reference_fit") {
        const asked = deviceQuestionLines(check);
        if (asked) {
          fit.push(...asked.map((line) => provenLine(line, proven)));
          return;
        }
        const insertion = insertionLine(check, key);
        if (insertion) {
          fit.push(insertion);
          return;
        }
      }
      const title = firstSentence(readable(check.message));
      geometry.push(plainLine(key, "geometry", [check], {
        pass: title, other: title, incomplete: S.proof.incompleteTitle(cardWords(check.id)),
      }));
    });

  // What the product is for heads "Must do" for every version that was built.
  const top = result && (result.status === "ok" || result.status === "check_error") ? [briefProofLine(result, proven)] : [];
  const groups = [
    group("must", S.proof.groups.must, must, top),
    group("rules", S.rules.title, rules),
    group("fit", S.proof.groups.fit, fit),
    group("geometry", S.proof.groups.geometry, geometry),
    group("prints", S.proof.groups.prints, prints),
  ].filter((entry) => entry.id === "must" || entry.shown > 0);
  const lines = groups.flatMap((entry) => entry.lines);

  const failing = lines.filter((line) => line.status === "fail");
  const unmet = lines.filter((line) => line.unmet);
  const problems = [...failing, ...unmet];
  const asking = (line: ProofLine) => line.status === "warn" && line.asksMeasurement && !line.unmet;
  const notes = lines.filter((line) => line.status === "warn" && line.icon === "note");
  const guesses = guessesOf(result, must, fit.filter(asking)).filter((guess) => !isProven(guess, proven));

  const actionable = problems.filter((line) => !line.viewingOnly);
  const designProblems = actionable.filter((line) => line.group !== "prints").length;
  const blocking = failing.filter((line) => line.key !== "exported_files").length;
  const built = !result?.error && (result?.status === "ok" || (result?.status === "check_error" && failing.some((line) => !line.viewingOnly)));
  const design = checks.filter((row) => !PRINTER_IDS.includes(row.id) && !(viewingOnly && row.id === "exported_files"));
  const missingCollision = parts.length > 1 && collide.length === 0;
  return {
    groups,
    design: checkOutcome(design, parts, SOLIDS, !built || missingCollision || guesses.length > 0),
    printer: checkOutcome(byId(PRINTER_IDS), parts, PRINTER_IDS, !built),
    designProblems,
    printerOnlyBlock: designProblems === 0 && blocking > 0,
    sharedWall: checks.some(repeats),
    passed: groups.reduce((sum, entry) => sum + entry.passed, 0),
    shown: groups.reduce((sum, entry) => sum + entry.shown, 0),
    counts: { ...countsOf(lines), measure: guesses.length },
    problems: problems.length,
    actionableProblems: actionable.length,
    blocking,
    toMeasure: guesses.length,
    notes: notes.length,
    incomplete: lines.filter((line) => line.incomplete && line.status !== "fail"),
    guessedLabels: guesses.filter((guess) => guess.param !== null).map((guess) => guess.label),
    guesses,
    firstProblem: actionable[0] ?? problems[0] ?? null,
    unmet,
    firstNote: notes[0] ?? null,
    hasContract: contract.length > 0,
  };
}

/** An orientation chosen in Prepare can have its own inconclusive check. */
export function reviewChecks(proof: Proof, layout: readonly CheckResult[] = []): string[] {
  const notes = new Set(proof.incomplete.map((line) => line.title));
  if (proof.shown === 0) notes.add(S.proof.noChecks);
  for (const check of layout.filter(incomplete)) {
    const known = [...GEOMETRY_LINES, ...PRINT_LINES].find((line) => line.ids.includes(check.id));
    const what = known?.titles.incomplete ?? S.proof.incompleteTitle(cardWords(check.id));
    notes.add(what);
  }
  return [...notes];
}

export type VerdictKind = "none" | "problems" | "measure" | "notes" | "ready";

/** Worst first: problems, then numbers to measure, then notes, then ready (5.1). */
export function verdictKind(proof: Proof, hasVersion: boolean): VerdictKind {
  if (!hasVersion) return "none";
  if (proof.actionableProblems > 0) return "problems";
  if (proof.firstProblem?.viewingOnly) return "notes";
  if (proof.toMeasure > 0) return "measure";
  return proof.design === "passed" && proof.printer === "passed" ? "ready" : "notes";
}

/** The status line of a project card and of a first version's marker (4.2). */
export function statusLine(proof: Proof): { kind: VerdictKind; text: string } {
  const kind = verdictKind(proof, true);
  switch (kind) {
    case "problems":
      return { kind, text: proof.printerOnlyBlock ? S.card.printBlocked : S.card.problems(proof.actionableProblems) };
    case "measure":
      return { kind, text: S.card.toMeasure(proof.toMeasure) };
    case "notes":
      if (proof.firstProblem?.viewingOnly) return { kind, text: proof.firstProblem.title };
      if (proof.shown === 0) return { kind, text: S.proof.noChecks };
      if (proof.incomplete.length > 0 || proof.notes === 0) return { kind, text: S.proof.incomplete };
      return { kind, text: S.card.notes(proof.notes) };
    default:
      return { kind, text: S.card.ready };
  }
}
