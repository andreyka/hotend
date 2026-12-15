// Compare the two saved versions, never local drafts or the adjacent version number.
// A changed requirement target, its measured outcome, and its source are independent.
import type { EngineResult, ProvenGuess, Value } from "@/lib/core";

import { dimensions, partWords, plainLine, sized } from "./format";
import { rulesOf } from "./formal";
import { proofOf, type ProofLine } from "./proof";
import { sizesOf, type Size } from "./sizes";
import { S } from "./strings";

export function sourceName(provenance: string, source?: string | null): string {
  switch (provenance) {
    case "measured": return S.sizes.measured;
    case "standard": return S.sizes.standard;
    case "calibrated": return S.sizes.calibrated;
    case "style": case "design": return S.sizes.design;
    case "derived": return S.sizes.derived;
    case "guessed": return S.sizes.guess;
    case "web": return source ? `${S.sizes.web} · ${plainLine(source, 48)}` : S.sizes.web;
    default: return S.sizes.unknown;
  }
}

type Fields = Record<string, Value>;

function text(value: Value | undefined) {
  return typeof value === "string" ? value : "";
}

function target(data: Fields): string {
  const R = S.requirements;
  if (data.requirement_kind === "wall_min" && typeof data.value === "number") return R.min(sized(data.value, "mm"));
  if (Array.isArray(data.size) && data.size.length === 3 && data.size.every((n) => typeof n === "number")) {
    if (data.requirement_kind === "cavity_min") return R.min(dimensions(data.size, 3));
    if (data.requirement_kind === "outer_max") return R.max(dimensions(data.size, 3));
  }
  return [text(data.reference), text(data.fit_class)].filter(Boolean).map(partWords).join(" · ");
}

function calculated(data: Fields): string | null {
  if (data.requirement_kind === "wall_min" && typeof data.thinnest === "number") return sized(data.thinnest, "mm");
  if (data.requirement_kind === "outer_max" && Array.isArray(data.actual) && data.actual.length === 3 &&
    data.actual.every((n) => typeof n === "number")) return dimensions(data.actual, 3);
  return null;
}

function requirements(result: EngineResult) {
  const rows = new Map<string, Fields>();
  for (const { id, data } of result.checks ?? []) {
    if (id === "contract" && data && typeof data === "object" && !Array.isArray(data) && text(data.requirement)) {
      rows.set(text(data.requirement), data);
    }
  }
  return rows;
}

function changedTarget(before: Fields, after: Fields): boolean {
  if (text(before.target_sha256) && text(after.target_sha256)) return before.target_sha256 !== after.target_sha256;
  // Older versions have no digest. Compare only recorded target fields, never
  // changing observations (such as the part's outside bounds or thinnest wall).
  return ["requirement_kind", "size", "value", "parts", "params", "reference", "fit_class"].some((field) =>
    before[field] !== undefined && after[field] !== undefined &&
    JSON.stringify(before[field]) !== JSON.stringify(after[field]),
  );
}

function describe(size: Size) {
  return `${sized(size.value, size.unit)} · ${sourceName(size.provenance, size.source)}`;
}

export function requirementReview(result: EngineResult, proven: readonly ProvenGuess[], parent?: EngineResult) {
  const proof = proofOf(result, proven);
  const sizes = new Map(sizesOf(result).map((size) => [size.name, size]));
  const rows = requirements(result);
  const lines = new Map(proof.groups.flatMap((group) => group.lines).map((line) => [line.key, line]));
  const changes: { label: string; detail: string }[] = [];
  const R = S.requirements;
  if (parent) {
    const previous = requirements(parent);
    for (const [id, old] of previous) {
      const now = rows.get(id);
      if (!now) changes.push({ label: partWords(id), detail: R.removed });
      else if (changedTarget(old, now)) {
        const was = target(old), next = target(now);
        changes.push({ label: partWords(id), detail: was && next && was !== next ? `${was} → ${next}` : R.target });
      } else if (text(old.provenance) && text(now.provenance) && old.provenance !== now.provenance) {
        changes.push({ label: partWords(id), detail: S.requirements.source });
      }
    }
    for (const id of rows.keys()) if (!previous.has(id)) changes.push({ label: partWords(id), detail: R.added });
    const oldRules = new Map(rulesOf(parent.checks).map((rule) => [rule.id, rule]));
    const newRules = new Map(rulesOf(result.checks).map((rule) => [rule.id, rule]));
    for (const [id, rule] of newRules) {
      const prior = oldRules.get(id);
      if (!prior) changes.push({ label: S.rules.changed(rule.name), detail: R.added });
      else if (prior.digest && rule.digest && prior.digest !== rule.digest) {
        changes.push({ label: S.rules.changed(rule.name), detail: R.target });
      }
    }
    for (const [id, rule] of oldRules) {
      if (!newRules.has(id)) changes.push({ label: S.rules.changed(rule.name), detail: R.removed });
    }
    const prior = new Map(sizesOf(parent).map((size) => [size.name, size]));
    for (const [name, old] of prior) {
      const now = sizes.get(name);
      if (!now) changes.push({ label: old.label, detail: `${describe(old)} → ${R.removed}` });
      else if (old.value !== now.value || old.unit !== now.unit || old.source !== now.source || old.provenance !== now.provenance) {
        changes.push({ label: now.label, detail: `${describe(old)} → ${describe(now)}` });
      }
    }
    for (const [name, now] of sizes) if (!prior.has(name)) changes.push({ label: now.label, detail: `${R.added} · ${describe(now)}` });
  }
  const open = new Set(proof.guesses.map((guess) => guess.param));
  const entries = [...rows].flatMap(([id, data]) => {
    const line = lines.get(`contract:${id}`);
    if (!line) return [];
    const names = new Set([...(Array.isArray(data.params) ? data.params.map(text) : []), ...line.guessed]);
    const inputs = [...names].flatMap((name) => {
      const size = sizes.get(name);
      if (!size) return [];
      const evidence = proven.some((entry) => entry.guess.name === name);
      return [{ size, evidence, measure: open.has(name) }];
    });
    const measure = inputs.some((input) => input.measure) || line.asksMeasurement;
    const gauge = data.requirement_kind === "fit" && data.provenance === "guessed" && !measure && line.status === "warn";
    return [{ id, line, inputs, target: target(data), actual: calculated(data), source: sourceName(text(data.provenance)), gauge, measure }];
  });
  return { entries, changes, toMeasure: proof.toMeasure };
}

export function requirementState(line: ProofLine, measure: boolean, gauge: boolean) {
  const R = S.requirements;
  if (line.unmet || line.status === "fail") return R.unmet;
  if (line.incomplete) return R.needsCheck;
  if (measure) return R.needsMeasure;
  if (gauge) return R.needsTest;
  if (line.status === "pass") return R.checked;
  return line.printProven ? R.print : R.needsCheck;
}
