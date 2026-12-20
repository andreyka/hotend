// What changed between two versions (DESIGN_SPEC 4.3.1 "Version markers", 5.5). Sizes
// come from the versions' params; parts and proof need both engine results.
import type { EngineResult, PartSummary, ProvenGuess, Version } from "@/lib/core";

import { dimensions, plain, sized, weight } from "./format";
import { countsText, proofOf, reviewChecks, standing, statusLine, type Proof } from "./proof";
import { S } from "./strings";

export type SizeChange = { name: string; label: string; unit: string; from: number; to: number };
export type PartChange = { name: string; size: string | null; mass: string | null; volume?: string; change?: string };

export type VersionDiff = {
  sizes: SizeChange[];
  parts: PartChange[];
  nowPasses: string[];
  nowFails: string[];
  /** The STEP and viewing outcomes can change while the combined check still fails. */
  fileChange?: string;
  incomplete: string[];
  /** "Same proof: 10 pass · 3 notes." when no proof line changed state. */
  sameProof: string | null;
};

function label(name: string, ...results: (EngineResult | null | undefined)[]): { label: string; unit: string } {
  for (const result of results) {
    const spec = result?.param_specs?.[name];
    if (spec) return { label: spec.label || name, unit: spec.unit };
  }
  return { label: name, unit: "mm" };
}

export function sizeChanges(
  before: Version | null | undefined,
  after: Version,
  afterResult?: EngineResult | null,
  beforeResult?: EngineResult | null,
): SizeChange[] {
  if (!before) return [];
  return Object.entries(after.params).flatMap(([name, to]) => {
    const from = before.params[name];
    if (from === undefined || from === to) return [];
    return [{ name, ...label(name, afterResult, beforeResult), from, to }];
  });
}

function extent(part: PartSummary): number[] {
  return part.bbox.max.map((max, axis) => max - (part.bbox.min[axis] ?? 0));
}

function partChanges(before: readonly PartSummary[], after: readonly PartSummary[]): PartChange[] {
  const prior = new Map(before.map((part) => [part.name, part]));
  const changes: PartChange[] = [];
  for (const part of after) {
    const old = prior.get(part.name);
    prior.delete(part.name);
    if (!old) {
      changes.push({ name: part.name, change: S.rail.added, size: dimensions(extent(part)), mass: null });
      continue;
    }
    const was = dimensions(extent(old));
    const now = dimensions(extent(part));
    const size = was === now ? null : `${was.replace(/ mm$/, "")} → ${now}`;
    const massWas = old.mass_estimate_g === null ? null : weight(old.mass_estimate_g);
    const massNow = part.mass_estimate_g === null ? null : weight(part.mass_estimate_g);
    const mass =
      massWas === null || massNow === null || massWas === massNow
        ? null
        : `${massWas.replace(/ g$/, "")} → ${massNow}`;
    // A hole or cutout can change the part without changing its outside size
    // or its displayed weight. Equal summaries alone cannot prove equal solids.
    const delta = Number((part.volume - old.volume).toFixed(2));
    const volume = !size && !mass && delta ? `${delta > 0 ? "+" : ""}${plain(delta)} mm³` : undefined;
    const moved = part.bbox.min.some((v, i) => Math.abs(v - (old.bbox.min[i] ?? v)) > 0.001);
    const changed = part.faces !== old.faces || Math.abs(part.area - old.area) > 0.01;
    const change = size || mass || volume ? undefined : moved ? S.rail.moved : changed ? S.rail.shape : undefined;
    if (size || mass || volume || change) changes.push({ name: part.name, size, mass, volume, change });
  }
  for (const name of prior.keys()) changes.push({ name, change: S.rail.removed, size: null, mass: null });
  return changes;
}

type ProofChanges = Pick<VersionDiff, "nowPasses" | "nowFails" | "fileChange">;

function proofChanges(before: Proof, after: Proof): ProofChanges {
  const was = new Map(before.groups.flatMap((group) => group.lines).map((line) => [line.key, line]));
  const changes: ProofChanges = { nowPasses: [], nowFails: [] };
  for (const line of after.groups.flatMap((group) => group.lines)) {
    const previous = was.get(line.key);
    if (!previous) continue;
    const state = standing(line);
    // A failed combined report alone cannot say whether STEP failed or went unchecked.
    if (previous.viewingOnly !== line.viewingOnly && state !== "pass") {
      changes.fileChange = line.viewingOnly ? line.title : S.rail.stepLost;
    } else if (state !== standing(previous)) {
      if (state === "pass") changes.nowPasses.push(line.title);
      if (state === "problem") changes.nowFails.push(line.title);
    }
  }
  return changes;
}

/** What a version changed against the one before it. */
export function diffVersions(
  before: { version: Version; result: EngineResult | null | undefined } | null,
  after: { version: Version; result: EngineResult | null | undefined },
): VersionDiff {
  const afterProof = proofOf(after.result);
  if (!before) {
    return { sizes: [], parts: [], nowPasses: [], nowFails: [], incomplete: [], sameProof: null };
  }
  const changes = proofChanges(proofOf(before.result), afterProof);
  // An incomplete check can follow a pass or another note. Never call it unchanged.
  const incomplete = after.result ? reviewChecks(afterProof) : [];
  const same = !changes.fileChange && changes.nowPasses.length === 0 && changes.nowFails.length === 0 && incomplete.length === 0;
  return {
    sizes: sizeChanges(before.version, after.version, after.result, before.result),
    parts: before.result && after.result ? partChanges(before.result.parts ?? [], after.result.parts ?? []) : [],
    ...changes,
    incomplete,
    sameProof: same && after.result ? S.rail.sameProof(countsText(afterProof.counts)) : null,
  };
}

/** "Hotend" for a written model, "Height set to 46 mm" for one changed size. */
export function versionOrigin(
  version: Version,
  parent: Version | null | undefined,
  result?: EngineResult | null,
): string {
  if (version.origin === "import_step") return S.marker.imported;
  if (version.origin === "print_variant") return S.marker.split;
  if (version.origin === "edit_features") return S.marker.featureEdit;
  if (version.origin === "rebuild") return S.marker.builtAgain;
  if (version.origin !== "set_parameter") return S.marker.written;
  const change = sizeChanges(parent, version, result)[0];
  if (change) return S.marker.sizeSet(change.label, sized(change.to, change.unit));
  // Older projects recorded a calibration rebuild as an unchanged parameter.
  const names = Object.keys(version.params);
  const same = parent != null && names.length === Object.keys(parent.params).length && names.every((name) => parent.params[name] === version.params[name]);
  return same ? S.marker.builtAgain : S.marker.sizeChanged;
}

/** "v2 · Hotend", "v3 · Height set to 46 mm". */
export function versionLabel(
  version: Version,
  parent: Version | null | undefined,
  result?: EngineResult | null,
): string {
  return `v${version.number} · ${versionOrigin(version, parent, result)}`;
}

/** The lines under a marker in the conversation: at most three. `proven`: the guesses of the
 *  version a person's own report of a print proves, left out as the Proof list leaves them. */
export function markerLines(
  before: { version: Version; result: EngineResult | null | undefined } | null,
  after: { version: Version; result: EngineResult | null | undefined; proven?: readonly ProvenGuess[] },
): string[] {
  if (!after.result) return [];
  if (!before) return [statusLine(proofOf(after.result, after.proven ?? [])).text];
  const diff = diffVersions(before, after);
  const lines: string[] = [];
  // Keep problems and incomplete checks visible even when many sizes changed.
  if (diff.nowFails.length > 0) lines.push(S.marker.nowFails(diff.nowFails.join(", ")));
  if (diff.fileChange) lines.push(diff.fileChange);
  if (diff.incomplete.length > 0) lines.push(diff.incomplete.join(", "));
  if (after.version.origin !== "set_parameter") {
    for (const size of diff.sizes) {
      lines.push(S.marker.sizeChange(size.label, sized(size.from, size.unit).replace(/ mm$/, ""), sized(size.to, size.unit)));
    }
  }
  if (diff.nowPasses.length > 0) lines.push(S.marker.nowPasses(diff.nowPasses.join(", ")));
  if (lines.length === 0) return [diff.sameProof ?? S.marker.same];
  return lines.slice(0, 3);
}

function dotOrigin(origin: Version["origin"]): string {
  switch (origin) {
    case "rebuild":
      return S.rail.dotRebuilt;
    case "print_variant":
      return S.rail.dotSplit;
    case "edit_features":
      return S.rail.dotFeatureEdit;
    case "set_parameter":
      return S.rail.dotSize;
    default:
      return S.rail.dotWritten;
  }
}

/** The accessible name of a dot on the rail. */
export function dotName(version: Version, result: EngineResult | null | undefined): string {
  const proof = result ? proofOf(result) : null;
  const state = proof && proof.problems > 0 ? `, ${S.rail.dotProblems(proof.problems)}` : "";
  return S.rail.dotName(version.number, dotOrigin(version.origin)) + state;
}
