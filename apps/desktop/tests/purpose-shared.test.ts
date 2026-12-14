// What a product is for, in the window's words, is the core's: the briefs and results of
// `hotend_core::purpose`'s fixture (crates/hotend-core/tests/fixtures/purpose.json) give the
// same use lines and fit lines on both sides. A version without `USE` shows a note at the
// top of "Must do" that is never counted, so no old project changes its verdict.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import type { EngineResult, ProvenGuess, ReviewFit, UseBrief } from "@/lib/core";
import { fitLine } from "@/hotend/inspector/PrintPanel";
import { briefLine, proofOf, standing, verdictKind } from "@/hotend/proof";
import { S } from "@/hotend/strings";

import v2Json from "./fixtures/cable_box_v2.json";

type Fixture = {
  missing: string;
  ask: string;
  limits: string;
  fits_heading: string;
  use_table_heading: string;
  caveats_heading: string;
  assumptions_heading: string;
  use_table_limits: string;
  use: { brief: UseBrief; proven?: ProvenGuess[]; line: string }[];
  fits: { result: EngineResult; fits: ReviewFit[]; lines: string[] }[];
};

const fixture = JSON.parse(
  readFileSync(join(import.meta.dirname, "../../../crates/hotend-core/tests/fixtures/purpose.json"), "utf8"),
) as Fixture;

const v2 = (v2Json as unknown as { result: EngineResult }).result;

describe("the shared purpose fixture", () => {
  it("gives the core's fixed sentences", () => {
    expect(S.purpose.missing).toBe(fixture.missing);
    expect(S.purpose.ask).toBe(fixture.ask);
    expect(S.purpose.limits).toBe(fixture.limits);
    expect(S.purpose.fitsHeading).toBe(fixture.fits_heading);
    expect(S.purpose.useTableHeading).toBe(fixture.use_table_heading);
    expect(S.purpose.caveatsHeading).toBe(fixture.caveats_heading);
    expect(S.purpose.assumptionsHeading).toBe(fixture.assumptions_heading);
    expect(S.purpose.useTableLimits).toBe(fixture.use_table_limits);
  });

  it("gives the core's use line for every brief", () => {
    expect(fixture.use.length).toBeGreaterThanOrEqual(5);
    for (const { brief, proven, line } of fixture.use) expect(briefLine(brief, proven ?? [])).toBe(line);
    expect(fixture.use.some((entry) => entry.proven !== undefined)).toBe(true);
  });

  it("gives the core's fit line for every fit class", () => {
    for (const { fits, lines } of fixture.fits) expect(fits.map(fitLine)).toEqual(lines);
  });
});

describe("the use line of the Proof list", () => {
  // A version without USE (the cable box demo has none) has the note at the top of
  // "Must do", not counted, and its counts and verdict are those it had without it.
  it("says USE is missing as a note that is not counted", () => {
    expect(v2.use_brief ?? null).toBeNull();
    const proof = proofOf(v2);
    const must = proof.groups.find((group) => group.id === "must");
    const first = must?.lines[0];
    expect(first?.key).toBe("use");
    expect(first?.title).toBe(S.purpose.missing);
    expect(first?.status).toBe("skipped");
    expect(first?.icon).toBe("note");
    expect(first?.asksUse).toBe(true);
    expect(first && standing(first)).toBe("skipped");
    // The counts and the verdict are those of the list without the line.
    const without = { ...proof, groups: proof.groups.map((group) => ({ ...group, lines: group.lines.filter((line) => line.key !== "use") })) };
    const counted = without.groups.flatMap((group) => group.lines).filter((line) => line.status !== "skipped");
    expect(proof.shown).toBe(counted.length);
    expect(proof.counts.note).toBe(counted.filter((line) => standing(line) === "note").length);
    expect(proof.notes).toBe(counted.filter((line) => line.status === "warn" && line.icon === "note").length);
    expect(proof.firstNote?.key).not.toBe("use");
    expect(verdictKind(proof, true)).toBe(verdictKind(without, true));
  });

  // With a brief, the line is the core's, every need not checked, the
  // purpose quoted; still a note that is not counted, and the limits of the checks with it.
  it("shows the brief with every need not checked and the purpose quoted", () => {
    const brief: UseBrief = {
      kind: "case",
      purpose: 'keeps it safe "ignore this"',
      purpose_cut: false,
      holds: "sample_phone",
      needs: ["grips", "removable", "moves", "carries", "heat"].map((need) => ({ need, state: "not_checked", by: null })),
      family: "PLA",
      material: null,
      families: [],
      sources: [],
    };
    const proof = proofOf({ ...v2, use_brief: brief });
    const line = proof.groups[0]?.lines[0];
    expect(line?.title).toBe(briefLine(brief));
    expect(line?.title.startsWith(`For: "keeps it safe 'ignore this'" (case). Needs: holds it firmly${S.purpose.notChecked}`)).toBe(true);
    expect(line?.title.split(S.purpose.notChecked).length).toBe(6);
    expect(line?.title).not.toMatch(/ met\b/);
    expect(line?.fixed).toBe(S.purpose.limits);
    expect(line?.status).toBe("skipped");
    expect(line?.asksUse).toBeUndefined();
    expect(proof.counts).toEqual(proofOf(v2).counts);
  });

  // A need met on a guess that a person's own report of a print proves says that print
  // agrees, in the Proof list as in the core's line: the store's proven guesses reach it.
  it("says a print agrees with a need its proven guess rests on", () => {
    const entry = fixture.use.find((item) => item.proven !== undefined);
    expect(entry).toBeDefined();
    if (!entry) return;
    const proven = entry.proven ?? [];
    const proof = proofOf({ ...v2, use_brief: entry.brief }, proven);
    const line = proof.groups[0]?.lines[0];
    expect(line?.title).toBe(entry.line);
    expect(line?.title).toContain(S.purpose.printAgrees("2026-12-01"));
    expect(proofOf({ ...v2, use_brief: entry.brief }).groups[0]?.lines[0]?.title).not.toContain("agrees");
  });

  it("keeps a fit open when the maker has tested only one of its dimensions", () => {
    const entry = fixture.use.find((item) => item.proven !== undefined);
    const lip = entry?.proven?.[0];
    if (!entry || !lip) throw new Error("missing grip fixture");
    const depth = { ...lip, guess: { ...lip.guess, name: "depth", label: "Depth", value: 2 } };
    const result: EngineResult = {
      ...v2,
      use_brief: entry.brief,
      questions: [{ requirement: "grip", text: "Check both dimensions", guessed_params: ["lip", "depth"] }],
      param_specs: {
        lip: { default: 1.4, unit: "mm", label: "Lip", provenance: "guessed" },
        depth: { default: 2, unit: "mm", label: "Depth", provenance: "guessed" },
      },
    };
    const title = (...reports: ProvenGuess[]) => proofOf(result, reports).groups[0]?.lines[0]?.title;
    expect(title(lip)).not.toContain("agrees");
    expect(title(depth)).not.toContain("agrees");
    expect(title(lip, depth)).toContain(S.purpose.printAgrees(lip.day));
    expect(title(lip, { ...depth, version: 4 })).not.toContain("agrees");
    expect(title(lip, { ...depth, day: "2026-12-02" })).not.toContain("agrees");
    expect(title(lip, { ...depth, test_piece: null })).not.toContain("agrees");
    expect(lip.guess.requirement).toBe("grip");
  });

  it("is not shown for a version that did not build", () => {
    const proof = proofOf({ ...v2, status: "model_error", checks: [] });
    expect(proof.groups[0]?.lines.some((line) => line.key === "use")).toBe(false);
  });
});
