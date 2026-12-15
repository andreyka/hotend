// Display evidence from the saved check. The desktop does not evaluate the
// expression, infer a safe interval from samples or apply a solver suggestion.
import type { CheckResult, ParamSpec, Value } from "@/lib/core";

import { partWords, plainLine } from "./format";
import { S } from "./strings";

function fields(value: Value | undefined): Record<string, Value> {
  return value && typeof value === "object" && !Array.isArray(value) ? value : {};
}

function names(value: Value | undefined): string[] {
  return Array.isArray(value) ? value.filter((name): name is string => typeof name === "string" && !!name) : [];
}

function finite(value: Value | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

// Keep the recorded precision. Distinct sides of a tight limit can round to
// the same value at the two decimals normally shown on sliders.
function quantity(value: number | string, unit: string) {
  const suffix = unit === "deg" ? "°" : ["g", "mm"].includes(unit) ? ` ${unit}` : "";
  return `${value}${suffix}`;
}

function sidesOf(data: Record<string, Value>): string | null {
  const { left, right, left_exact: a, right_exact: b } = data;
  if (!finite(left) || !finite(right)) return null;
  const unit = typeof data.unit === "string" ? data.unit : "";
  // The worker compares exact fractions before serializing the numeric sides.
  // A rounded tie can conceal a strict difference. Never convert these strings back to floats.
  if (left === right && typeof a === "string" && typeof b === "string" && a.trim() && b.trim() && a !== b) {
    return S.rules.values(quantity(a, unit), quantity(b, unit));
  }
  return S.rules.values(quantity(left, unit), quantity(right, unit));
}

function settings(value: Value | undefined, specs: Record<string, ParamSpec>, offset = false): string[] {
  return Object.entries(fields(value)).flatMap(([name, number]) => {
    if (!finite(number)) return [];
    const spec = specs[name];
    const label = plainLine(spec?.label || partWords(name), 64);
    const sign = offset ? (number > 0 ? "+" : "") : "= ";
    return [`${label} ${sign}${quantity(number, spec?.unit ?? "")}`];
  });
}

export type DimensionRule = {
  id: string;
  name: string;
  key: string;
  expression: string;
  sides: string | null;
  offsets: string | null;
  nominal: string | null;
  summary: string;
  params: string[];
  choices: { name: string; label: string }[];
  varying: string[];
  conflicts: string[];
  example: string[];
  suggestion: string[];
  blocked: boolean;
  precisionLost: boolean;
  warning: boolean;
  digest: string | null;
};

export function ruleOf(check: CheckResult, specs: Record<string, ParamSpec> = {}): DimensionRule | null {
  if (check.id !== "design_laws") return null;
  const data = fields(check.data);
  if (typeof data.law !== "string" || !data.law || typeof data.current_met !== "boolean" ||
    data.could_not_run === true || check.status === "skipped") return null;
  const R = S.rules;
  const params = [...new Set(names(data.params))];
  const precisionLost = data.cad_precision === false;
  const offsets = settings(data.worst_offsets, specs, true);
  const summary = precisionLost ? R.precision
    : data.range === "infeasible" ? R.conflict
      : !data.current_met || check.status === "fail" ? R.failed
        : data.range === "holds" ? R.holds : data.range === "fixed" ? R.fixed
          : data.range === "counterexample" ? R.counterexample : R.unknown;
  return {
    id: data.law,
    name: plainLine(partWords(data.law), 64),
    key: `law:${data.law}`,
    expression: typeof data.expression === "string" ? plainLine(data.expression, 512) : "",
    sides: sidesOf(data),
    offsets: offsets.length ? R.offsets(offsets.join(", ")) : null,
    nominal: offsets.length && typeof data.cad_inputs_met === "boolean" ? R.nominal(data.cad_inputs_met) : null,
    precisionLost,
    summary,
    params,
    varying: names(data.varying).map((name) => specs[name]?.label || partWords(name)),
    choices: [...new Set([...params, ...Object.keys(fields(data.suggestion))])].flatMap((name) => {
      const spec = specs[name];
      return spec?.provenance === "style" ? [{ name, label: spec.label || name }] : [];
    }),
    conflicts: names(data.conflict).map((name) => plainLine(partWords(name), 64)),
    example: settings(data.witness, specs),
    suggestion: settings(data.suggestion, specs),
    blocked: check.status === "fail",
    warning: check.status === "warn",
    digest: typeof data.target_sha256 === "string" ? data.target_sha256 : null,
  };
}

export function rulesOf(checks: readonly CheckResult[] = [], specs?: Record<string, ParamSpec>): DimensionRule[] {
  return checks.flatMap((check) => {
    const rule = ruleOf(check, specs);
    return rule ? [rule] : [];
  });
}

export function motionOf(check: CheckResult) {
  const data = fields(check.data);
  if (check.id !== "motion" || typeof data.path !== "string" || !data.path ||
    data.could_not_run === true || check.status === "skipped") return null;
  // A continuous claim needs both explicit coverage and a known method.
  const continuous = data.continuous === true && data.scope === "continuous_translation";
  const sampled = data.continuous === false && data.scope === "sampled_rigid_motion";
  if (!continuous && !sampled) return null;
  const name = plainLine(partWords(data.path), 64);
  const M = S.motion;
  const collision = fields(data.collision);
  const parts = names(collision.parts);
  let summary: string | null = null;
  if (check.status === "pass") {
    if (continuous) summary = M.all;
    else if (finite(data.poses_checked) && data.poses_checked > 0 && data.poses_checked === data.samples) {
      const partial = finite(data.sampled_only_pairs) && finite(data.pairs_per_pose) && data.sampled_only_pairs > 0
        ? M.partial(data.sampled_only_pairs, data.pairs_per_pose) : "";
      summary = M.some(data.poses_checked, partial);
    }
  } else if (check.status === "fail" && parts.length === 2 && finite(collision.volume_mm3)) {
    // Numeric JSON is rounded to four places. A very narrow interior hit can
    // appear at 0 or 1 unless we use the worker's precise replay position.
    const replay = typeof collision.fraction_decimal === "string" && collision.fraction_decimal.trim()
      ? Number(collision.fraction_decimal) : NaN;
    const fraction = Number.isFinite(replay) ? replay : collision.fraction;
    const method = collision.method === "box_sweep" ? M.sweep :
      finite(collision.step) && finite(data.steps) ? M.sample(collision.step, data.steps) : null;
    if (method && finite(fraction) && fraction >= 0 && fraction <= 1) {
      const rounded = Number((100 * fraction).toPrecision(10));
      const percent = String(rounded === 100 && fraction < 1 ? 100 * fraction : rounded);
      summary = M.collision(parts.map((part) => plainLine(partWords(part), 36)).join(" and "),
        String(collision.volume_mm3), percent, method);
    }
  }
  return { key: `motion:${data.path}`, title: continuous ? M.continuous(name) : M.sampled(name), summary, parts };
}
