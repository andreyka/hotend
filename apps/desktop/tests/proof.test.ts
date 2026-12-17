// Proof, sizes and the version comparison, on the engine's recorded results of the cable
// box demo (the scripted agent's v1 with thin walls, and v2). The example
// meets its 120 x 60 mm inside size (the screw post stands outside an end wall), so a
// requirement that is not met is made from v2 by `unmetRoom`.
import { describe, expect, it } from "vitest";

import type { CheckResult, EngineResult, ProjectDetail, Version } from "@/lib/core";
import { countsText, proofOf, readable, statusLine, verdictKind } from "@/hotend/proof";
import { percentOf, sizesOf, snapped, stepOf } from "@/hotend/sizes";
import { S } from "@/hotend/strings";
import { designVerdict, prepareVerdict, printVerdict, stageMarks, type VerdictInput } from "@/hotend/verdict";
import { railDots } from "@/hotend/VersionRail";
import { diffVersions, dotName, markerLines, versionLabel } from "@/hotend/versions";

import detailJson from "./fixtures/cable_box_detail.json";
import v1Json from "./fixtures/cable_box_v1.json";
import v2Json from "./fixtures/cable_box_v2.json";

const v1 = v1Json as unknown as { version: Version; result: EngineResult };
const v2 = v2Json as unknown as { version: Version; result: EngineResult };
const detail = detailJson as unknown as ProjectDetail;

/** The room requirement as the engine reports it when something stands in the space. */
const unmetRoom = (result: EngineResult): EngineResult => ({
  ...result,
  checks: (result.checks ?? []).map((check) =>
    check.id === "contract" && (check.data as { requirement?: string }).requirement === "holds_power_strip"
      ? {
          ...check,
          message:
            "Requirement 'holds_power_strip' (guessed) is NOT met: no 120 x 60 x 36 mm cuboid fits inside 'box' (something stands in the free space); with the other two sizes kept, at most about 114.0 mm along X, 54.0 mm along Y fits.",
          data: { ...(check.data as object), met: false, fits_at_most: { x: 114.0024, y: 54.0024, z: 0 } } as never,
        }
      : check,
  ),
});

describe("the Proof list", () => {
  it("counts the lines of the cable box by what there is to do about them, never as a fraction", () => {
    const proof = proofOf(v2.result);
    expect([proof.passed, proof.shown]).toEqual([10, 15]);
    // "10 of 15" read as five failures. The power strip fits as built; its size is a guess.
    // What there is to measure is the guesses, as the verdict bar counts them: the two
    // lines that ask rest on three sizes.
    expect(proof.counts).toEqual({ problem: 0, pass: 10, measure: 3, note: 3 });
    expect(countsText(proof.counts)).toBe("10 pass · 3 estimates · 3 notes");
    expect(proof.groups.map((group) => countsText(group.counts))).toEqual([
      "2 pass · 2 estimates · 1 note",
      "3 pass · 1 note",
      "1 pass",
      "4 pass · 1 note",
    ]);
    expect(proof.toMeasure).toBe(3);
    expect(proof.notes).toBe(3);
    // In the order they are asked about: the power strip's room first, then the cable slot.
    expect(proof.guessedLabels).toEqual(["Inside width", "Inside depth", "Cable slot"]);
    expect(proof.groups.map((group) => group.id)).toEqual(["must", "fit", "geometry", "prints"]);
  });

  it("shows the exported files as one scoped line, and a failed export check as a problem", () => {
    const row = (status: "pass" | "fail", message: string): EngineResult => ({
      ...v2.result,
      checks: [...(v2.result.checks ?? []), { id: "exported_files", status, severity: "error", message, part: null, data: {} }],
    });
    const before = proofOf(v2.result);
    const good = proofOf(row("pass", "The STEP and 3MF files were read back and match the design: all 2 parts, sizes, volume and holes."));
    const line = good.groups.find((group) => group.id === "geometry")?.lines.find((entry) => entry.key === "exported_files");
    expect(line).toMatchObject({ status: "pass", title: "STEP and 3MF export checks passed" });
    expect(good.counts).toEqual({ ...before.counts, pass: before.counts.pass + 1 });

    const bad = proofOf(row("fail", "The exported files do not match the design. 3MF: the part 'lid' is missing."));
    expect(bad.problems).toBe(1);
    // A slice writes its own file: the version can still be prepared and printed.
    expect(bad.blocking).toBe(0);
    expect(bad.firstProblem).toMatchObject({
      key: "exported_files",
      title: "STEP or 3MF export check failed",
      summary: "The exported files do not match the design.",
    });
    expect(bad.firstProblem?.entries[0]?.message).toContain("the part 'lid' is missing");
  });

  it("is no change between versions that one has the row of its files and the other not yet", () => {
    const withRow: EngineResult = {
      ...v2.result,
      checks: [...(v2.result.checks ?? []), { id: "exported_files", status: "pass", severity: "error", message: "ok", part: null, data: {} }],
    };
    const diff = (after: EngineResult) => diffVersions({ version: v1.version, result: v1.result }, { version: v2.version, result: after });
    expect(JSON.stringify(diff(withRow))).not.toContain("STEP and 3MF");
    expect(diff(withRow)).toEqual(diff(v2.result));
  });

  it("calls the example's room inside a guess to measure: it is met as built", () => {
    const proof = proofOf(v2.result);
    const room = proof.groups[0]?.lines.find((entry) => entry.key === "contract:holds_power_strip");
    expect(room).toMatchObject({ status: "warn", unmet: false, icon: "question" });
    expect(room?.summary).toBe("A 120 × 60 × 36 mm block fits inside the box.");
    expect(proof.problems).toBe(0);
    expect(proof.unmet).toEqual([]);
    expect(verdictKind(proof, true)).toBe("measure");
    expect(statusLine(proof)).toEqual({ kind: "measure", text: "3 estimates" });
  });

  it("calls a requirement that is not met a problem, whoever the number came from", () => {
    const proof = proofOf(unmetRoom(v2.result));
    // The first line of "What it must do" says what the product is for; the requirements follow.
    const line = proof.groups[0]?.lines[1];
    // The engine marks it "warn" because the size is a guess; the part still does not fit.
    expect(line).toMatchObject({ key: "contract:holds_power_strip", status: "warn", unmet: true, icon: "problem" });
    expect(line?.summary).toBe("A 120 × 60 × 36 mm block does not fit inside the box: something stands in the way, and only about 114 × 54 mm is free.");
    expect(line?.fixed).toBe("Does not fit as built. Measuring will not fix this; ask Hotend to make room.");
    expect(line?.verdict).toBe("The box is too small inside: 114 × 54 mm free, 120 × 60 mm needed");
    expect(proof.problems).toBe(1);
    expect(proof.firstProblem?.key).toBe("contract:holds_power_strip");
    expect(proof.unmet.map((entry) => entry.key)).toEqual(["contract:holds_power_strip"]);
    // It is not what the engine failed: Prepare stays open, and says so before a print.
    expect(proof.blocking).toBe(0);
    expect(verdictKind(proof, true)).toBe("problems");
    expect(statusLine(proof)).toEqual({ kind: "problems", text: "1 problem" });
    // The same requirement, met (the recorded v2): a guess to measure, as before.
    const fits = proofOf(v2.result);
    expect(fits.problems).toBe(0);
    expect(fits.groups[0]?.lines.find((entry) => entry.key === "contract:holds_power_strip")).toMatchObject({ unmet: false, icon: "question" });
    expect(verdictKind(fits, true)).toBe("measure");
    expect(statusLine(fits)).toEqual({ kind: "measure", text: "3 estimates" });
  });

  it("says a thin wall once, in one plain sentence, with the place it is at", () => {
    const proof = proofOf(v1.result);
    const lines = proof.groups.flatMap((group) => group.lines);
    // The requirement and the print check measured the same wall: one line, one problem.
    expect(lines.filter((line) => line.status === "fail").map((line) => line.key)).toEqual(["contract:walls_print"]);
    expect(lines.some((line) => line.key === "min_wall")).toBe(false);
    const wall = lines.find((line) => line.key === "contract:walls_print");
    expect(wall?.summary).toBe("A wall of the box is 0.6 mm thick. The design calls for at least 0.8 mm.");
    expect(proof).toMatchObject({ design: "failed", printer: "failed", sharedWall: true, printerOnlyBlock: false });
    expect(wall?.spot).toEqual({ part: "box", at: [-9.1902, 31, 32.8061], label: "0.6 mm" });
    expect(proof.blocking).toBe(1);
    // A thin wall nothing in the contract speaks of keeps its own line under "How it prints".
    const alone = proofOf({ ...v1.result, checks: (v1.result.checks ?? []).filter((check) => check.id !== "contract") });
    const print = alone.groups.flatMap((group) => group.lines).find((line) => line.key === "min_wall");
    expect(print).toMatchObject({ status: "fail", summary: "A wall of the box is 0.6 mm thick. This printer needs 0.8 mm." });
    expect(print?.spot?.label).toBe("0.6 mm");
  });

  it("has no line for a contract the model did not write", () => {
    const none: EngineResult = {
      ...v2.result,
      checks: [
        ...(v2.result.checks ?? []).filter((check) => check.id !== "contract"),
        { id: "contract", status: "skipped", part: null, message: "Skipped: the model declares no CONTRACT.", data: {} } as never,
      ],
    };
    const proof = proofOf(none);
    expect(proof.hasContract).toBe(false);
    // Only the note that the script declares no USE, which is not counted.
    expect(proof.groups[0]).toMatchObject({ id: "must", shown: 0 });
    expect(proof.groups[0]?.lines.map((line) => [line.key, line.status])).toEqual([["use", "skipped"]]);
    expect(JSON.stringify(proof)).not.toContain("declares no CONTRACT");
  });

  it("puts the problems of the first version first", () => {
    // The thin wall is v1's one problem; its room inside is met.
    const proof = proofOf(v1.result);
    expect(proof.problems).toBe(1);
    expect(proof.firstProblem?.status).toBe("fail");
    expect(verdictKind(proof, true)).toBe("problems");
    expect(statusLine(proof).text).toBe("1 problem");
    const both = proofOf(unmetRoom(v1.result));
    expect(both.problems).toBe(2);
    expect(both.firstProblem?.status).toBe("fail");
    expect(statusLine(both).text).toBe("2 problems");
    expect(proofOf(undefined).shown).toBe(0);
  });
});

describe("CAD and printer results", () => {
  // Complete per-part evidence, without the fixture's open estimates and warnings.
  const complete: EngineResult = {
    ...v2.result, param_specs: {}, questions: [],
    checks: (v2.result.checks ?? []).filter((row) => row.status !== "warn" || row.id === "overhangs")
      .map((row) => row.id === "overhangs" ? { ...row, status: "pass" } : row),
  };
  const change = (id: string, status: CheckResult["status"], data?: CheckResult["data"]): EngineResult => ({
    ...complete, status: status === "fail" ? "check_error" : "ok",
    checks: complete.checks?.map((row) => row.id === id && row.part === "box" ? { ...row, status, data: data ?? row.data } : row),
  });

  it("reports saved checks independently, including unresolved estimates and ordinary warnings", () => {
    expect(proofOf(complete)).toMatchObject({ design: "passed", printer: "passed" });
    expect(proofOf(v2.result)).toMatchObject({ design: "unverified", printer: "review" });
    expect(proofOf(undefined)).toMatchObject({ design: "unverified", printer: "unverified" });
    expect(proofOf({ ...complete, status: "timeout" })).toMatchObject({ design: "unverified", printer: "unverified" });
    expect(proofOf({ ...complete, checks: complete.checks?.filter((row) => row.id !== "manifold" || row.part !== "lid") }))
      .toMatchObject({ design: "unverified", printer: "passed" });
    expect(proofOf(change("bed_contact", "skipped"))).toMatchObject({ design: "passed", printer: "unverified" });
    expect(proofOf(change("min_wall", "fail", { could_not_run: true })))
      .toMatchObject({ design: "passed", printer: "unverified", blocking: 1 });
  });

  it.each(["min_wall", "fits_build_volume", "bed_contact", "overhangs", "small_features"])(
    "keeps the CAD result for review but blocks Prepare and Print on %s", (id) => {
      const result = change(id, "fail");
      const proof = proofOf(result);
      expect(proof).toMatchObject({ design: "passed", printer: "failed", printerOnlyBlock: true, blocking: 1 });
      expect(proof.firstProblem?.group).toBe("prints");
      expect(statusLine(proof).text).toBe(S.card.printBlocked);
      const input = {
        project: detail, results: { 2: result }, look: null, run: null, rebuild: null, jobs: [], slice: null, now: 0,
      } as unknown as VerdictInput;
      expect(stageMarks(input)).toMatchObject({ design: "done", prepare: "problem" });
      expect(designVerdict(input)?.sentence).toContain(S.card.printBlocked);
      for (const verdict of [prepareVerdict(input), printVerdict(input)]) {
        expect(verdict).toMatchObject({
          icon: "problem", sentence: S.verdict.printerBlock, primary: { action: { do: "go", stage: "design" } },
        });
      }
    },
  );

  const files: CheckResult = {
    id: "exported_files", part: null, severity: "error", status: "fail", message: "The viewing file differs.",
    data: { formats: { step: "pass", threemf: "fail" } },
  };
  const withFiles = (result: EngineResult, ...rows: CheckResult[]): EngineResult => ({
    ...result, checks: [...(result.checks ?? []), ...rows],
  });
  const inputOf = (result: EngineResult) => ({
    project: detail, results: { 2: result }, look: null, run: null, rebuild: null, jobs: [], slice: null, now: 0,
  } as unknown as VerdictInput);

  it.each(["failed", "unverified"] as const)("keeps verified STEP separate when the viewing 3MF is %s", (issue) => {
    const data = issue === "failed" ? files.data : { formats: { step: "pass", threemf: "unverified" }, could_not_run: true };
    const result = withFiles(complete, { ...files, data });
    const proof = proofOf(result);
    expect(proof).toMatchObject({
      design: "passed", printer: "passed", designProblems: 0, problems: 1, printerOnlyBlock: false, blocking: 0,
      firstProblem: { key: "exported_files", status: "fail", title: S.proof.viewing[issue], entries: [{ message: files.message }] },
    });
    expect(statusLine(proof)).toEqual({ kind: "notes", text: S.proof.viewing[issue] });
    const input = inputOf(result);
    expect(stageMarks(input)).toMatchObject({ design: "done", prepare: "none", print: "none" });
    expect(designVerdict(input)).toMatchObject({
      icon: "note", sentence: S.proof.viewing[issue], primary: { action: { do: "export-step" } },
    });
    expect(printVerdict(input)?.sentence).toBe(S.verdict.sliceFirst);
  });

  it("preserves CAD problems, incomplete checks, estimates and printer blocks alongside a viewing failure", () => {
    const badSolid = withFiles(change("valid_solid", "fail"), files);
    expect(proofOf(badSolid)).toMatchObject({ design: "failed", designProblems: 1, problems: 2, blocking: 1 });
    expect(designVerdict(inputOf(badSolid))?.primary?.action.do).not.toBe("export-step");
    expect(proofOf(withFiles(change("manifold", "skipped"), files)).design).toBe("unverified");
    expect(proofOf(withFiles({ ...complete, status: "check_error" }, files)).design).toBe("unverified");
    expect(proofOf(withFiles(v2.result, files)).design).toBe("unverified");
    const blocked = withFiles(change("fits_build_volume", "fail"), files);
    expect(proofOf(blocked)).toMatchObject({
      design: "passed", printer: "failed", printerOnlyBlock: true, firstProblem: { group: "prints" }, blocking: 1,
    });
    const input = inputOf(blocked);
    expect(stageMarks(input)).toMatchObject({ design: "done", prepare: "problem" });
    for (const verdict of [prepareVerdict(input), printVerdict(input)]) {
      expect(verdict).toMatchObject({ icon: "problem", sentence: S.verdict.printerBlock });
    }
  });

  it("compares only actionable problems when deciding whether to undo a size edit", () => {
    const project: ProjectDetail = {
      ...detail,
      versions: detail.versions.map((version) => version.number === 2 ? { ...version, origin: "set_parameter" } : version),
    };
    const edit = (before: EngineResult, after: EngineResult) => designVerdict({
      ...inputOf(after), project, results: { 1: before, 2: after },
    });
    const small = unmetRoom(v2.result);
    const both = withFiles(small, files);
    expect(proofOf(both)).toMatchObject({ problems: 2, actionableProblems: 1 });
    expect(statusLine(proofOf(both)).text).toBe("1 problem");
    expect(edit(small, both)).toEqual(edit(small, small));
    expect(edit(small, both)?.primary?.action.do).toBe("ask-fix");
    const newProblem = edit(v2.result, small);
    expect(newProblem?.primary?.action.do).toBe("undo-change");
    expect(newProblem?.sentence).toContain("gives 1 problem");
    expect(edit(v2.result, both)).toEqual(newProblem);
    expect(edit(withFiles(v2.result, files), small)).toEqual(newProblem);
  });

  it("shows a change in STEP verification even when both combined comparisons fail", () => {
    const version = (row: CheckResult) => ({ version: v2.version, result: withFiles(complete, row) });
    const verified = version(files);
    const badStep = version({ ...files, data: { formats: { step: "fail", threemf: "pass" } } });
    const unchecked = version({ ...files, data: { formats: { step: "unverified", threemf: "pass" }, could_not_run: true } });
    for (const other of [badStep, unchecked]) {
      expect(diffVersions(verified, other)).toMatchObject({ fileChange: S.rail.stepLost, sameProof: null });
      expect(markerLines(verified, other)).toEqual([S.rail.stepLost]);
      expect(markerLines(other, verified)).toEqual([S.proof.viewing.failed]);
    }
    const unverifiedMesh = version({ ...files, data: { formats: { step: "pass", threemf: "unverified" }, could_not_run: true } });
    expect(markerLines(verified, unverifiedMesh)).toEqual([S.proof.viewing.unverified]);
    expect(diffVersions(verified, verified).sameProof).toBeTruthy();
  });

  it("requires one consistent whole-model report with a positive STEP result", () => {
    const reports: CheckResult[][] = [
      [files, files],
      [{ ...files, part: "lid" }],
      [{ ...files, severity: "warning" }],
      [{ ...files, data: {} }],
      [{ ...files, data: { formats: { step: "pass", threemf: "fail" }, sha256: { step: "subset" } } }],
      [{ ...files, data: { formats: { step: "pass", threemf: "fail" }, could_not_run: "false" } }],
      [{ ...files, data: { formats: { threemf: "fail" } } }],
      [{ ...files, data: { formats: { step: "fail", threemf: "pass" } } }],
      [{ ...files, data: { formats: { step: "unverified", threemf: "pass" }, could_not_run: true } }],
      [{ ...files, data: { formats: { step: "pass", threemf: "fail" }, could_not_run: true } }],
      [{ ...files, data: { formats: { step: "pass", threemf: "unverified" } } }],
      [{ ...files, status: "pass", data: { formats: { threemf: "pass" } } }],
    ];
    for (const rows of reports) {
      const result = withFiles(complete, ...rows);
      expect(proofOf(result).design).not.toBe("passed");
      expect(designVerdict(inputOf(result))?.primary?.action.do).not.toBe("export-step");
    }
  });

  it("distinguishes partial nozzle reach from a printer-size failure", () => {
    const proof = proofOf(change("fits_build_volume", "warn", {
      nozzles: [{ nozzle_id: 0, fits: true }, { nozzle_id: 1, fits: false }],
    }));
    expect(proof).toMatchObject({ design: "passed", printer: "review", blocking: 0 });
    expect(proof.firstNote).toMatchObject({ key: "fits_build_volume", title: "Fits with some nozzles only" });
  });

  it("treats explicit minimum walls and future checks as design evidence", () => {
    const failed: CheckResult = {
      id: "contract", status: "fail", part: "box", severity: "error", message: "A wall is below the design minimum.",
      data: { requirement: "shell", requirement_kind: "wall_min", thinnest: 1, value: 1.5, met: false },
    };
    for (const row of [failed, { ...failed, id: "new_design_test" }]) {
      const proof = proofOf({ ...complete, checks: [...(complete.checks ?? []), row] });
      expect(proof).toMatchObject({ design: "failed", printer: "passed", printerOnlyBlock: false, blocking: 1 });
      expect(proof.firstProblem?.group).not.toBe("prints");
    }
    const different = change("min_wall", "fail", { min_wall: 1.2, thinnest: 1 });
    expect(proofOf({ ...different, checks: [...(different.checks ?? []), failed] }))
      .toMatchObject({ design: "failed", printer: "failed", sharedWall: false, problems: 2 });
  });
});

describe("incomplete checks", () => {
  const row = (id: string, status: CheckResult["status"], part: string | null, data: CheckResult["data"] = {}): CheckResult => ({
    id, status, part, severity: "error", message: `${part ?? id} ${status}.`, data,
  });
  const result = (...checks: CheckResult[]): EngineResult => ({ ...v2.result, checks, param_specs: {}, questions: [] });
  const skipped = row("min_wall", "skipped", "lid");

  it.each(["min_wall", "valid_solid", "fits_build_volume", "overhangs", "small_features", "bed_contact", "exported_files"])(
    "never calls a partial %s result a pass, in either order", (id) => {
      const good = row(id, "pass", "box");
      const unknown = row(id, "skipped", "lid");
      for (const checks of [[good, unknown], [unknown, good]]) {
        const proof = proofOf(result(...checks));
        expect(proof.counts).toEqual({ problem: 0, pass: 0, measure: 0, note: 1 });
        expect(proof.incomplete).toHaveLength(1);
        expect(proof.incomplete[0]).toMatchObject({
          status: "warn", icon: "note", parts: ["lid"],
          entries: [{ status: "skipped", part: "lid", message: unknown.message }],
        });
        expect(proof.incomplete[0]?.title).toContain("incomplete");
        expect(statusLine(proof)).toEqual({ kind: "notes", text: S.proof.incomplete });
      }
    },
  );

  it("retains every skipped part, with a review action in place of a ready verdict", () => {
    const after = result(row("min_wall", "skipped", "box"), skipped);
    const proof = proofOf(after);
    expect(proof.incomplete[0]?.parts).toEqual(["box", "lid"]);
    expect(proof.incomplete[0]?.entries.map((entry) => entry.status)).toEqual(["skipped", "skipped"]);
    expect(proof.blocking).toBe(0);
    const verdict = designVerdict({
      project: detail, results: { 2: after }, look: null, run: null, rebuild: null, now: 0,
    } as unknown as VerdictInput);
    expect(verdict).toMatchObject({
      icon: "note", sentence: "Wall thickness check incomplete", primary: { action: { do: "read-note" } },
    });
  });

  it("flags an inconclusive result on a version marker even when the old result was already a warning", () => {
    const after = { version: v2.version, result: result(skipped) };
    for (const status of ["pass", "warn", "fail"] as const) {
      const before = { version: v1.version, result: result(row("min_wall", status, "lid")) };
      expect(diffVersions(before, after).sameProof).toBeNull();
      expect(markerLines(before, after)).toContain(S.proof.wall.incomplete);
    }
  });

  it("keeps a real failure first, without discarding a second part that could not be checked", () => {
    const proof = proofOf(result(skipped, row("min_wall", "fail", "box")));
    expect(proof.blocking).toBe(1);
    expect(proof.firstProblem).toMatchObject({ title: S.proof.wall.other, status: "fail" });
    expect(proof.firstProblem?.entries.map((entry) => entry.status)).toEqual(["skipped", "fail"]);
    const deduped = proofOf({ ...v1.result, checks: [...(v1.result.checks ?? []), skipped] });
    expect(deduped.blocking).toBe(1);
    expect(deduped.incomplete.map((line) => line.key)).toContain("min_wall");
  });

  it("keeps an engine failure blocking without asserting it found thin walls", () => {
    const proof = proofOf(result(row("min_wall", "fail", "lid", { could_not_run: true })));
    expect(proof.blocking).toBe(1);
    expect(proof.firstProblem).toMatchObject({ status: "fail", title: S.proof.wall.incomplete });
  });

  it("separates a missing requirement or fit from an inconclusive one", () => {
    const good = row("min_wall", "pass", "box");
    const single = {
      ...result(good, row("contract", "skipped", null), row("parts_do_not_intersect", "skipped", null),
        row("fit_pairs", "skipped", null), row("parameter_ranges", "skipped", null)),
      parts: v2.result.parts?.slice(0, 1),
    };
    expect(proofOf(single).incomplete).toEqual([]);
    // Only a single printer check ran. The skipped placeholders do not prove the model.
    expect(statusLine(proofOf(single))).toEqual({ kind: "notes", text: S.proof.incomplete });
    const unresolved = proofOf(result(good,
      row("fit_pairs", "skipped", null, { declared: 1 }),
      row("contract", "skipped", "box", { requirement: "room", requirement_kind: "cavity_min", not_checkable: true }),
      row("fit_pairs", "pass", "box", { instance: "snap_1" }),
      row("fit_pairs", "skipped", "lid", { instance: "snap_1" }),
    ));
    expect(unresolved.passed).toBe(1);
    expect(unresolved.incomplete).toHaveLength(3);
    expect(unresolved.notes).toBe(3);
    expect(statusLine(unresolved).text).toBe(S.proof.incomplete);
  });

  it("does not mark a version ready while it has no check results", () => {
    expect(statusLine(proofOf(undefined)).text).toBe(S.proof.noChecks);
    expect(statusLine(proofOf(result())).text).toBe(S.proof.noChecks);
    expect(verdictKind(proofOf(undefined), false)).toBe("none");
  });
});

/** A synthetic case, 100 × 60 × 10 mm, with guessed opening sizes (round numbers only). */
function guessed(checks: unknown[], questions: unknown[] = [], extra: Record<string, unknown> = {}): EngineResult {
  const spec = (label: string, value: number) => ({ default: value, min: 0, max: 100, unit: "mm", label, provenance: "guessed" });
  return {
    protocol: 0,
    op: "build",
    status: "ok",
    param_specs: { cam_w: spec("Camera width", 60), cam_h: spec("Camera height", 20), lip: spec("Lip", 2) },
    params: { cam_w: 60, cam_h: 20, lip: 2 },
    parts: [],
    checks,
    questions,
    ...extra,
  } as unknown as EngineResult;
}

const CAM_Q = {
  requirement: "camera_opening",
  text: "Camera opening width of 'case' (60 mm) depends on a value that was guessed (Camera width). Please measure it. Note: width of the bump",
  guessed_params: ["cam_w"],
};

/** The engine's row of a guessed `dimension`: a warn, not checkable, with its question. */
function dimensionRow(question: typeof CAM_Q | null, kind = "dimension") {
  return {
    id: "contract",
    status: "warn",
    severity: "error",
    part: "case",
    message: `${question?.text ?? ""} Not checkable: Requirement 'camera_opening' (guessed) is not checkable: a dimension named in words has no place on the solid.`,
    data: {
      kind: "requirement",
      requirement: "camera_opening",
      requirement_kind: kind,
      provenance: "guessed",
      params: question?.guessed_params ?? [],
      parts: ["case"],
      met: null,
      question,
      note: "width of the bump",
      not_checkable: true,
      reason: "a dimension named in words has no place on the solid",
    },
  };
}

const DEVICE = {
  id: "reference_fit",
  status: "warn",
  severity: "error",
  part: null,
  message: "Not fully proven: the model relies on 3 number(s) of the Sample phone that are not verified (camera_plateau, usb_c). 2 question(s) for the user say what to check.",
  data: {
    kind: "provenance",
    proven: false,
    unverified: [],
    questions: [
      { requirement: "sample_phone_camera_plateau", text: "Sample phone: measure the camera plateau to where the back is flat.", guessed_params: [] },
      { requirement: "sample_phone_usb_c", text: "Sample phone: measure the height of the USB-C opening.", guessed_params: [] },
    ],
  },
};

describe("guesses", () => {
  it("shows a guessed dimension's question and counts the guess once", () => {
    const proof = proofOf(guessed([dimensionRow(CAM_Q)], [CAM_Q]));
    // The first line of "What it must do" says what the product is for; the requirements follow.
    const line = proof.groups[0]?.lines[1];
    expect(line).toMatchObject({ key: "contract:camera_opening", icon: "question", guessed: ["cam_w"], asksMeasurement: false });
    expect(line?.fixed).toBe(readable(CAM_Q.text));
    // Camera width is counted once, as a size; the row that rests on it adds nothing.
    expect(proof.guesses.map((guess) => guess.label)).toEqual(["Camera width", "Camera height", "Lip"]);
    expect(proof.toMeasure).toBe(3);
  });

  it("never shows a guessed requirement it cannot check without its question, and never as a note", () => {
    // Pinned for every kind, the fit included: resting on a guess and not checkable is a
    // "?" row with the engine's question, counted to measure.
    const bare = { ...CAM_Q, guessed_params: [] as string[] };
    for (const kind of ["dimension", "fit", "cavity_min", "outer_max", "standoff", "reference_fit"]) {
      for (const question of [CAM_Q, bare]) {
        const proof = proofOf(guessed([dimensionRow(question, kind)], [question]));
        const line = proof.groups.flatMap((group) => group.lines).find((entry) => entry.key === "contract:camera_opening");
        expect(line?.icon, kind).toBe("question");
        expect(line?.fixed, kind).toBe(readable(question.text));
        expect(line?.fixed, kind).not.toBe(S.proof.guess.unknown);
        expect(proof.notes, kind).toBe(0);
        expect(verdictKind(proof, true), kind).toBe("measure");
      }
    }
    // The fixed sentence stays only for a row whose question has no text.
    const silent = proofOf(guessed([dimensionRow({ ...bare, text: "" })], []));
    expect(silent.groups[0]?.lines[1]?.fixed).toBe(S.proof.guess.unknown);
  });

  it("makes each question of a bought device a line to measure, never a note", () => {
    const proof = proofOf(guessed([DEVICE]));
    const asked = proof.groups.flatMap((group) => group.lines).filter((line) => line.key.startsWith("device:"));
    expect(asked.map((line) => [line.title, line.icon, line.group])).toEqual([
      ["Sample phone: measure the camera plateau to where the back is flat.", "question", "fit"],
      ["Sample phone: measure the height of the USB-C opening.", "question", "fit"],
    ]);
    expect(proof.notes).toBe(0);
    // Three guessed sizes and two numbers of the phone.
    expect(proof.toMeasure).toBe(5);
    expect(verdictKind(proof, true)).toBe("measure");
    expect(statusLine(proof)).toEqual({ kind: "measure", text: "5 estimates" });
  });

  it("lists first the guesses a requirement rests on, then the ones no requirement lists", () => {
    const height = { requirement: "camera_height", text: "Camera height of 'case' (20 mm) depends on a value that was guessed (Camera height). Please measure it.", guessed_params: ["cam_h"] };
    const lip = { requirement: "param_lip", text: "Lip 2 mm is Hotend's guess. Measure the real thing it stands for, or change it in Sizes.", guessed_params: ["lip"] };
    const row = (question: typeof height) => ({
      ...dimensionRow(CAM_Q),
      data: { ...dimensionRow(CAM_Q).data, requirement: question.requirement, params: question.guessed_params, question },
    });
    // The contract names camera height before camera width; Lip no requirement lists.
    const result = guessed([row(height), dimensionRow(CAM_Q)], [height, CAM_Q, lip]);
    const both = proofOf(result);
    expect(both.guesses.map((guess) => [guess.label, guess.value])).toEqual([
      ["Camera height", "20 mm"],
      ["Camera width", "60 mm"],
      ["Lip", "2 mm"],
    ]);
    expect(both.guesses[2]?.line).toBeNull();
    // The design verdict names the first of them.
    const input = {
      project: { project: { current_version: 1 }, chat: { current_version: 1 }, versions: [{ number: 1, origin: "write_model_code", parent: null, params: {} }] },
      results: { 1: result },
      look: null,
      run: null,
      rebuild: null,
      refused: null,
      rebuildError: null,
      canTalk: true,
      now: 0,
    } as unknown as VerdictInput;
    expect(designVerdict(input)?.sentence).toBe("Camera height 20 mm and 2 more are estimates");
    const one = guessed([row(height)], [height]);
    one.param_specs = { cam_h: one.param_specs?.cam_h } as never;
    expect(designVerdict({ ...input, results: { 1: one } } as VerdictInput)?.sentence).toBe("Camera height 20 mm is an estimate");
  });
});

describe("Sizes", () => {
  it("keeps a load out of dimension overlays even if it matches a side numerically", () => {
    const result = guessed(
      [{ id: "contract", data: { requirement: "seat", requirement_kind: "cavity_min", size: [60, 40, 20] } }],
      [{ requirement: "seat", guessed_params: ["load"] }],
      { param_specs: { load: { default: 60, unit: "g", label: "Load", provenance: "guessed" } }, params: { load: 60 } },
    );
    expect(sizesOf(result)[0]).toMatchObject({ value: 60, unit: "g", ask: { kind: "other", axis: null } });
  });

  it("groups what to measure, what to choose and what is fixed, with ranges and units", () => {
    const sizes = sizesOf(v2.result);
    const named = (group: string) => sizes.filter((size) => size.group === group).map((size) => size.name);
    // In the order of Hotend's questions (the power strip first, then the cable), not of
    // the alphabet: the first open row is what Hotend asked about first.
    expect(named("measure")).toEqual(["width", "depth", "cable"]);
    // Which side of the box the number is: the row names it, so that two sizes of one
    // cavity can be told apart.
    expect(sizes.find((size) => size.name === "width")?.ask).toEqual({ kind: "inside", part: "box", axis: 0, side: "long" });
    expect(sizes.find((size) => size.name === "depth")?.ask).toMatchObject({ kind: "inside", part: "box", axis: 1, side: "short" });
    expect(sizes.find((size) => size.name === "cable")?.ask).toEqual({ kind: "opening", part: "box", axis: null, side: null });
    expect(sizes.find((size) => size.name === "height")?.ask).toBeNull();
    expect(named("choices")).toEqual(["height", "wall"]);
    const height = sizes.find((size) => size.name === "height");
    expect(height).toMatchObject({ label: "Height", unit: "mm", value: 40, min: 26, max: 80 });
    const wall = sizes.find((size) => size.name === "wall");
    expect(wall).toMatchObject({ value: 2, min: 1.6, max: 3 });
  });

  it("steps and snaps inside the range", () => {
    const wall = { unit: "mm", min: 1.6, max: 3 };
    expect(stepOf(wall)).toBeLessThanOrEqual(0.1);
    expect(snapped(9, wall)).toBe(3);
    expect(snapped(0, wall)).toBe(1.6);
    expect(percentOf(40, 26, 80)).toBeCloseTo(25.93, 1);
    expect(percentOf(5, 5, 5)).toBe(0);
  });
});

describe("the version comparison", () => {
  const before = { version: v1.version, result: v1.result };
  const after = { version: v2.version, result: v2.result };

  it("says which sizes, parts and proof lines changed between v1 and v2", () => {
    const diff = diffVersions(before, after);
    expect(diff.sizes).toEqual([{ name: "wall", label: "Wall thickness", unit: "mm", from: 1, to: 2 }]);
    expect(diff.parts.map((part) => part.name)).toEqual(["box", "lid"]);
    // The screw post stands outside one end wall, so the box is longer than its inside plus walls.
    expect(diff.parts[0]?.size).toBe("129 × 62.5 × 40 → 130 × 64 × 40 mm");
    expect(diff.parts[0]?.mass).toBe("38 → 55 g");
    expect(diff.nowFails).toEqual([]);
    // One wall, said once (the print check of the same wall is folded into the requirement).
    expect(diff.nowPasses.sort()).toEqual(["Wall of the box"]);
    expect(diff.sameProof).toBeNull();
  });

  it("sums up what did not change instead of listing it", () => {
    const same = diffVersions(after, after);
    expect(same.sizes).toEqual([]);
    expect(same.parts).toEqual([]);
    expect(same.sameProof).toBe("Same proof: 10 pass · 3 estimates · 3 notes.");
    expect(diffVersions(null, before)).toEqual({ sizes: [], parts: [], nowPasses: [], nowFails: [], incomplete: [], sameProof: null });
  });

  it("labels versions and writes the lines under a marker", () => {
    expect(versionLabel(v2.version, v1.version, v2.result)).toBe("v2 · Hotend");
    expect(markerLines(null, before)).toEqual(["1 problem"]);
    expect(markerLines(before, after)).toEqual(["Wall thickness 1 → 2 mm", "Now passes: Wall of the box"]);
    const height: Version = { ...v2.version, number: 3, parent: 2, origin: "set_parameter", params: { ...v2.version.params, height: 46 } };
    expect(versionLabel(height, v2.version, v2.result)).toBe("v3 · Height set to 46 mm");
    expect(markerLines(after, { version: height, result: v2.result })).toEqual(["Same proof: 10 pass · 3 estimates · 3 notes."]);
    expect(dotName(v1.version, v1.result)).toBe("Version 1, written by Hotend, has 1 problem");
    expect(dotName(height, unmetRoom(v2.result))).toBe("Version 3, one size changed, has 1 problem");
  });

  it("collapses a run of changes to one size into its last dot", () => {
    const [first, second] = detail.versions as [Version, Version];
    const step = (number: number, parent: number, params: Record<string, number>): Version => ({
      ...second,
      number,
      parent,
      origin: "set_parameter",
      params: { ...second.params, ...params },
    });
    const versions = [
      first,
      second,
      step(3, 2, { height: 44 }),
      step(4, 3, { height: 46 }),
      step(5, 4, { height: 48 }),
      step(6, 5, { height: 48, wall: 2.4 }),
    ];
    expect(railDots(versions).map((dot) => [dot.version.number, dot.run])).toEqual([
      [1, 1],
      [2, 1],
      [5, 3],
      [6, 1],
    ]);
  });
});

describe("comparing feature edits", () => {
  it("distinguishes an interior cut from added and removed parts", () => {
    const [box, lid] = v2.result.parts ?? [];
    if (!box || !lid) throw new Error("Expected two cable box parts");
    const result = { ...v2.result, parts: [
      { ...box, volume: box.volume - 23.4 },
      { ...lid, name: "clip" },
    ] };
    const next = { ...v2.version, number: 3, parent: 2, origin: "edit_features" };
    const diff = diffVersions(v2, { version: next, result });
    expect(diff.parts).toMatchObject([
      { name: "box", volume: "-23.4 mm³" },
      { name: "clip", change: "Added" },
      { name: "lid", change: "Removed" },
    ]);
    expect(diffVersions({ version: v2.version, result: null }, { version: next, result }).parts).toEqual([]);
  });
});
