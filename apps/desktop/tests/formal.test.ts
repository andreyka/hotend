import { describe, expect, it } from "vitest";

import type { CheckResult, Value } from "@/lib/core";
import { proofOf } from "@/hotend/proof";
import { requirementReview } from "@/hotend/requirements";
import { S } from "@/hotend/strings";

import { v2 } from "./cable-box";

const row = (id: string, data: Record<string, Value>, status: CheckResult["status"] = "pass"): CheckResult => ({
  id, status, data, severity: "error", message: "Engine evidence.", part: null,
});
const law = (extra: Record<string, Value> = {}, status: CheckResult["status"] = "pass") =>
  row("design_laws", { law: "wall_height", expression: "height >= wall * 12", unit: "mm",
    current_met: true, left: 40, right: 24, range: "holds", params: ["height", "wall"], target_sha256: "abc", ...extra }, status);
const result = (...checks: CheckResult[]) => ({ ...v2.result, checks });

describe("dimension rules in Proof", () => {
  it("reports symbolic coverage independently of geometry, the contract and measurement counts", () => {
    const proof = proofOf(result(law()));
    expect(proof.hasContract).toBe(false);
    const [line] = proof.groups.find((group) => group.id === "rules")?.lines ?? [];
    expect(line).toMatchObject({ key: "law:wall_height", status: "pass", summary: S.rules.holds,
      rule: { expression: "height >= wall * 12", sides: "Left side 40 mm · Right side 24 mm" } });
    expect(proof.toMeasure).toBe(proofOf(result()).toMeasure);
    expect(proof.passed).toBe(1);
    expect(proof.blocking).toBe(0);
  });

  it("separates a counterexample from an unknown or fixed range without recommending the failing setting", () => {
    for (const [range, summary] of [["counterexample", S.rules.counterexample], ["unknown", S.rules.unknown], ["fixed", S.rules.fixed]] as const) {
      const proof = proofOf(result(law({ range, witness: range === "counterexample" ? { height: 26, wall: 3 } : null },
        range === "fixed" ? "pass" : "warn")));
      const line = proof.groups.find((group) => group.id === "rules")?.lines[0];
      expect(line?.summary).toBe(summary);
      expect(line?.rule?.example).toEqual(range === "counterexample" ? ["Height = 26 mm", "Wall thickness = 3 mm"] : []);
      expect(line?.rule?.suggestion).toEqual([]);
      expect(proof.blocking).toBe(0);
    }
  });

  it("exposes conflicting limits, preserves precision and blocks an invalid setting", () => {
    const proof = proofOf(result(law({ current_met: false, range: "infeasible", left: 0.5001, right: 0.5002,
      conflict: ["wall_height", "head_room"] }, "fail")));
    expect(proof.firstProblem?.rule).toMatchObject({
      conflicts: ["wall height", "head room"], sides: "Left side 0.5001 mm · Right side 0.5002 mm", blocked: true,
    });
    expect(proof.blocking).toBe(1);
    expect(proof.firstProblem?.entries[0]?.message).toBe("Engine evidence.");
    expect(proof.firstProblem?.summary).toBe(S.rules.conflict);
    expect(proofOf(result(law({ could_not_run: true }, "fail"))).firstProblem?.rule).toBeUndefined();
  });

  it("reveals a rounded tie only when the worker has two distinct exact sides", () => {
    const sides = (data: Record<string, Value>) => proofOf(result(law({
      left: 1, right: 1, current_met: false, left_exact: "1", ...data,
    }, "fail"))).firstProblem?.rule?.sides;
    const fraction = "10000000000000001/10000000000000000";
    expect(sides({ right_exact: fraction })).toBe(`Left side 1 mm · Right side ${fraction} mm`);
    expect(sides({ right_exact: fraction, right: 1.0001 })).toBe("Left side 1 mm · Right side 1.0001 mm");
    expect(sides({ left_exact: "1/1", right_exact: "1/1" })).toBe("Left side 1 mm · Right side 1 mm");
    expect(sides({ left_exact: fraction })).toBe("Left side 1 mm · Right side 1 mm");
    expect(sides({ right_exact: fraction, right: null })).toBeNull();
  });

  it("distinguishes a loss of precision in CAD from an unmet input rule", () => {
    const proof = proofOf(result(law({ cad_precision: false, current_met: false, range: "unknown" }, "fail")));
    expect(proof.blocking).toBe(1);
    expect(proof.firstProblem?.summary).toBe(S.rules.precision);
    expect(proof.firstProblem?.rule).toMatchObject({ precisionLost: true, blocked: true });
    expect(proofOf(result(law({ cad_precision: true }, "fail"))).firstProblem?.summary).toBe(S.rules.failed);
  });

  it("identifies assumed worst-case offsets separately from the original formula and any edits", () => {
    const proof = proofOf(result(law({ worst_offsets: { height: -0.2, wall: 0.1 }, left: 39.8, right: 25.2,
      cad_inputs_met: true, cad_inputs_scope: "nominal" })));
    const rule = proof.groups.find((group) => group.id === "rules")?.lines[0]?.rule;
    expect(rule?.expression).toBe("height >= wall * 12");
    expect(rule?.offsets).toBe("Worst case with assumed tolerances · Height -0.2 mm, Wall thickness +0.1 mm");
    expect(rule?.sides).toBe("Left side 39.8 mm · Right side 25.2 mm");
    expect(rule?.nominal).toBe("Nominal CAD inputs pass this rule. Tolerance offsets apply only to the formula.");
    expect(rule?.suggestion).toEqual([]);
    expect(rule?.summary).toContain("exact formula");
    expect(S.rules.scope).toContain("only at the current settings");
  });

  it("detects a change of rule, even with unchanged values and pass status", () => {
    expect(requirementReview(result(law({ target_sha256: "def" })), [], result(law())).changes)
      .toEqual([{ label: "Dimension rule · wall height", detail: S.requirements.target }]);
  });
});

describe("motion in Fit", () => {
  const data = { path: "lid_slide", continuous: false, scope: "sampled_rigid_motion", steps: 8, samples: 9, poses_checked: 9 };
  const line = (extra: Record<string, Value>, state: CheckResult["status"] = "pass") =>
    proofOf(result(row("motion", { ...data, ...extra }, state))).groups.find((group) => group.id === "fit")?.lines[0];

  it("keeps partial sampling distinct from full translation and from a static pose", () => {
    const sample = line({ sampled_only_pairs: 2, pairs_per_pose: 3 });
    expect(sample?.title).toBe("Sampled motion · lid slide");
    expect(sample?.summary).toContain("9 sampled positions");
    expect(sample?.summary).toContain("unverified for 2 of 3 part pairs");
    expect(line({ continuous: true, scope: "continuous_translation" })?.summary).toBe(S.motion.all);
    expect(line({ continuous: true })?.summary).not.toBe(S.motion.all);
    expect(line({ continuous: false, scope: "continuous_translation" })?.summary).not.toBe(S.motion.all);
    expect(line({ could_not_run: true }, "fail")?.incomplete).toBe(true);
  });

  it("reports the actual interior replay and differentiates a sampled collision", () => {
    const collision = { parts: ["lid", "left_wall"], volume_mm3: 0.1234, method: "box_sweep", fraction: 0,
      fraction_decimal: "0.000000452", step: null };
    const replay = line({ collision }, "fail");
    expect(replay?.summary).toContain("lid and left wall overlap by 0.1234 mm³ at 0.0000452% of travel (box sweep)");
    expect(replay?.entries[0]?.message).toBe("Engine evidence.");
    expect(line({ collision: { ...collision, method: "sample", step: 2, fraction: 0.25, fraction_decimal: "0.25" } }, "fail")?.summary)
      .toContain("25% of travel (sample 2/8)");
  });
});
