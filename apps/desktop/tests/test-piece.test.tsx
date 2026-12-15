// The region test piece (PROTOCOL 4.1, "Test pieces"): after a slice of the whole part the verdict's
// secondary slot offers a test piece of a region that rests on a guess, when the core offers
// one; a test piece's slice says so, its job is proposed as a test piece, and its review
// says it is a region, not the whole part. Nothing is added to the way of the whole print.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import type { CheckResult, CoreClient, PrintJob, PrintReview, SliceOutcome, Value } from "@/lib/core";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { PreparePanel } from "@/hotend/inspector/PreparePanel";
import { PrintPanel } from "@/hotend/inspector/PrintPanel";
import { proofOf } from "@/hotend/proof";
import { createHotendStore, testPieceOf, type HotendState, type HotendStore } from "@/hotend/store";
import { lowerFirst, S } from "@/hotend/strings";
import { measurementAdvice, prepareAdvice, prepareVerdict, stageMarks, type VerdictInput } from "@/hotend/verdict";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";

afterEach(cleanup);

const OFFER = {
  piece: { name: "camera", label: "Camera opening", part: "case" },
  share: 0.11,
  grams: 4,
  others: [{ name: "port", label: "USB-C port", part: "case" }],
};

const slice = (change: { offer?: typeof OFFER | null; piece?: boolean; sha?: string } = {}): SliceOutcome =>
  ({
    record: {
      project_id: PROJECT,
      version: 2,
      profile_hash: change.piece ? "piece" : "whole",
      profile: "demo-0.20mm",
      summary: null,
      job: {
        plate: 1,
        printer_id: "bambu-x2d",
        material: { id: "pla-basic", family: "PLA" },
        pieces: change.piece ? ["case_camera"] : ["case"],
        prepared_at_ms: 1,
        ...(change.piece ? { test_piece: OFFER.piece } : {}),
      },
      created_at_ms: 9e15,
    },
    summary: {
      status: "ok",
      output: "plate.gcode",
      sha256: change.sha ?? (change.piece ? "sha-of-the-piece" : "sha-of-the-whole"),
      time_s: change.piece ? 15 * 60 : 3 * 3600 + 180,
      filament: [{ slot: 0, grams: change.piece ? 5 : 96, material: "PLA" }],
      layers: 200,
      warnings: [],
      slicer: { name: "s", version: "1" },
    },
    preparation: null,
    output_path: "/tmp/plate.gcode",
    ...(change.offer ? { test_piece_offer: change.offer } : {}),
  }) as unknown as SliceOutcome;

const plates = () =>
  ({
    version: 2,
    created_at_ms: 1,
    plates: [{ index: 1, size: [256, 256], items: [] }],
    unplaced: [],
    checks: [],
    warnings: [],
    orientations: [],
    options: { copies: {}, orientations: {} },
  }) as unknown as HotendState["preparation"];

async function input(change: Partial<VerdictInput> = {}): Promise<VerdictInput> {
  const store = createHotendStore(cableBoxClient());
  await store.getState().openProject(PROJECT);
  return { ...store.getState(), canTalk: true, now: 1_000_000, preparation: plates(), ...change };
}

describe("the post-slice verdict", () => {
  it("keeps Review as its primary, and offers the test piece in the secondary slot", async () => {
    const verdict = prepareVerdict(await input({ slice: slice({ offer: OFFER }) }));
    expect(verdict?.sentence).toBe("Sliced: 3 h 3 min · 96 g");
    expect(verdict?.primary).toEqual({ label: "Review print", action: { do: "go", stage: "print" } });
    expect(verdict?.quiet).toEqual({ label: "Test the camera opening first (about 4 g)", action: { do: "test-piece", name: "camera" } });
  });

  it("has nothing in the secondary slot when the core offers no piece (no guess, or too dear)", async () => {
    const verdict = prepareVerdict(await input({ slice: slice({ offer: null }) }));
    expect(verdict?.quiet).toBeUndefined();
    expect(verdict?.primary?.label).toBe("Review print");
  });

  it("says a test piece is in view, with its own review and the way back to the whole part", async () => {
    const verdict = prepareVerdict(await input({ slice: slice({ piece: true }), wholeSlice: null }));
    expect(verdict?.sentence).toBe("Test piece of the camera opening sliced: 15 min · 5 g");
    expect(verdict?.primary?.action).toEqual({ do: "go", stage: "print" });
    expect(verdict?.quiet).toEqual({ label: "Slice the whole part", action: { do: "slice" } });
  });

  it("writes a label inside a sentence with a small first letter, but not an abbreviation", () => {
    expect(lowerFirst("Camera opening")).toBe("camera opening");
    expect(lowerFirst("USB-C port")).toBe("USB-C port");
    expect(lowerFirst("camera")).toBe("camera");
    expect(lowerFirst("")).toBe("");
    for (const said of [S.verdict.testFirst("Camera", "1 g"), S.print.testPiece("Camera", "case")]) {
      for (const word of [/will fit/i, /\bfine\b/i, /\bok\b/i, /\bsafe\b/i]) expect(said).not.toMatch(word);
    }
  });
});

describe("slicing and proposing a test piece", () => {
  it("slices the piece by name and proposes the job of the slice in view, by its kind", async () => {
    const slice_run = vi.fn((_project: string, _version: number, _profile: string, _plate: number | null, piece: string | null) =>
      Promise.resolve(piece === null ? slice({ offer: OFFER }) : slice({ piece: true })),
    );
    let jobs: PrintJob[] = [];
    const print_propose = vi.fn((_project: string, _version: number, _note: string, piece: string | null) => {
      const made = { id: "j", project_id: PROJECT, version: 2, slice_sha256: piece ? "sha-of-the-piece" : "sha-of-the-whole", status: "pending", detail: {} } as unknown as PrintJob;
      jobs = [made];
      return Promise.resolve(made);
    });
    const print_review = vi.fn(() => Promise.resolve({ job: jobs[0] } as unknown as PrintReview));
    const store = createHotendStore(
      cableBoxClient({
        slice_run: slice_run as never,
        print_propose: print_propose as never,
        print_review: print_review as never,
        print_jobs: vi.fn(() => Promise.resolve(jobs)),
        print_cancel: vi.fn(() => Promise.resolve(jobs[0] as PrintJob)) as never,
      }),
    );
    await store.getState().openProject(PROJECT);
    store.setState({ quality: "demo-0.20mm", preparation: plates() });
    expect(await store.getState().sliceTestPiece("camera")).toBe(true);
    expect(slice_run).toHaveBeenLastCalledWith(PROJECT, 2, "demo-0.20mm", 1, "camera");
    // The version's own layout stays in view.
    expect(store.getState().preparation).toEqual(plates());
    expect(testPieceOf(store.getState().slice)).toBe("camera");
    await store.getState().enterPrint();
    await settled();
    expect(print_propose).toHaveBeenLastCalledWith(PROJECT, 2, "", "camera");
    // The whole part again: proposed as the whole part.
    await store.getState().sliceNow();
    expect(slice_run).toHaveBeenLastCalledWith(PROJECT, 2, "demo-0.20mm", 1, null);
    expect(testPieceOf(store.getState().slice)).toBeNull();
    await store.getState().reviewAgain();
    await settled();
    expect(print_propose).toHaveBeenLastCalledWith(PROJECT, 2, "", null);
  });
});

describe("back from a test piece to the whole part", () => {
  async function pieceInView(whole: SliceOutcome | null) {
    const slice_run = vi.fn((_project: string, _version: number, _profile: string, _plate: number | null, piece: string | null) =>
      Promise.resolve(piece === null ? slice({ offer: OFFER, sha: "sha-sliced-again" }) : slice({ piece: true })),
    );
    const slice_get = vi.fn(() => Promise.resolve(whole));
    const store = createHotendStore(cableBoxClient({ slice_run: slice_run as never, slice_get: slice_get as never }));
    await store.getState().openProject(PROJECT);
    store.setState({ quality: "demo-0.20mm", preparation: plates() });
    expect(await store.getState().sliceTestPiece("camera")).toBe(true);
    const verdict = prepareVerdict({ ...store.getState(), canTalk: true, now: 1_000_000 });
    return { store, slice_run, verdict };
  }

  it("shows the whole part's current slice the core holds, without slicing it again", async () => {
    const { store, slice_run, verdict } = await pieceInView(slice({ offer: OFFER }));
    expect(verdict?.quiet).toEqual({ label: "Back to the whole part", action: { do: "whole-part" } });
    expect(slice_run).toHaveBeenCalledTimes(1);
    await store.getState().showWholePart();
    expect(slice_run).toHaveBeenCalledTimes(1);
    expect(testPieceOf(store.getState().slice)).toBeNull();
    expect(store.getState().slice?.summary.sha256).toBe("sha-of-the-whole");
    // In view again: the whole part's verdict, with its offer.
    const back = prepareVerdict({ ...store.getState(), canTalk: true, now: 1_000_000 });
    expect(back?.sentence).toBe("Sliced: 3 h 3 min · 96 g");
    expect(back?.quiet?.label).toBe("Test the camera opening first (about 4 g)");
  });

  it("slices the whole part when the core holds no current slice of it", async () => {
    const { store, slice_run, verdict } = await pieceInView(null);
    expect(verdict?.quiet).toEqual({ label: "Slice the whole part", action: { do: "slice" } });
    await store.getState().showWholePart();
    expect(slice_run).toHaveBeenCalledTimes(2);
    expect(slice_run).toHaveBeenLastCalledWith(PROJECT, 2, "demo-0.20mm", 1, null);
    expect(store.getState().slice?.summary.sha256).toBe("sha-sliced-again");
  });
});

async function open(children: React.ReactNode, state: Partial<HotendState>, answers: Partial<CoreClient> = {}): Promise<HotendStore> {
  let store: HotendStore | null = null;
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      store = found;
    }, [found]);
    const ready = useHotend((s) => s.project !== null);
    return ready ? children : null;
  }
  render(
    <MemoryRouter>
      <CoreContext value={cableBoxClient(answers)}>
        <HostProvider>
          <HotendProvider>
            <Grab />
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await (store as HotendStore | null)?.getState().openProject(PROJECT);
    await settled();
    (store as HotendStore | null)?.setState(state);
    await settled();
  });
  if (!store) throw new Error("the store was not created");
  return store;
}

const review = (piece: boolean, note: string | null = null): PrintReview =>
  ({
    job: { id: "job-1", project_id: PROJECT, version: 2, slice_sha256: piece ? "sha-of-the-piece" : "sha-of-the-whole", note: "", status: "pending", delivery: null, created_at_ms: 1, updated_at_ms: 2, detail: {} },
    delivery: { kind: "simulated_printer" },
    simulated: true,
    printer: null,
    plate: 1,
    pieces: [piece ? "case_camera" : "case"],
    summary: { plate: 1, estimated_seconds: 900, layers: 20, filaments: [], max_nozzle_c: 220, max_bed_c: 55, max_chamber_c: null, sha256: "s" },
    warnings: [],
    spools: [],
    guesses: [],
    test_piece: piece ? { piece: OFFER.piece, share_of_full_time: 0.26, note } : null,
  }) as unknown as PrintReview;

const pocket = (data: Record<string, Value> = {}, status: CheckResult["status"] = "warn"): CheckResult => ({
  id: "reference_fit", status, severity: "error", part: null,
  message: "The spring bend is uncertain at the tightest gap.",
  data: {
    kind: "pocket", pocket: "phone_case", reference: "phone", fit_class: "hold",
    clearance_proven: true, path_clear: false, direction: [0, 0, 1], blocked: [{ part: "case", volume: 433 }],
    held: { way: "spring_cuts", bound: { state: "not_decided", ok: null } },
    ...data,
  },
});

describe("the whole design in Prepare", () => {
  const reports = ["width", "depth", "cable"].map((name) => ({
    guess: { name, label: name }, version: 2, delivery: "export_to_folder", day: "2026-12-01",
  }));

  it("keeps the first unproven dimension in view, even after a slice, using only this version's reports", async () => {
    const store = await open(<PreparePanel />, { preparation: plates(), look: 1, proven: { 1: reports } });
    const box = screen.getByTestId("prepare-advice");
    expect(box.textContent).toContain("Inside width 120 mm and 2 more are estimates");
    expect(box.textContent).toContain("You can slice with these estimates. Actual fit may vary.");
    expect(screen.getByRole("link", { name: "Edit estimates in Design" }).getAttribute("href")).toBe(`/hotend/p/${PROJECT}/design`);
    const state = () => ({ ...store.getState(), canTalk: true, now: 1_000_000 });
    expect(prepareVerdict(state())).toMatchObject({ icon: "question", primary: { action: { do: "slice" } } });
    expect(stageMarks(state()).prepare).toBe("measure");
    act(() => store.setState({ proven: { 2: reports.slice(0,1) }, slice: slice({ offer: OFFER }) }));
    expect(box.textContent).toContain("Inside depth 60 mm and 1 more are estimates");
    expect(prepareVerdict(state())).toMatchObject({ icon: "question", quiet: { action: { do: "test-piece" } } });
    expect(stageMarks(state()).prepare).toBe("measure");
    act(() => store.setState({ proven: { 2: reports } }));
    expect(screen.queryByTestId("prepare-advice")).toBeNull();
    expect(prepareVerdict(state())?.icon).toBe("ok");
    expect(stageMarks(state()).prepare).toBe("done");
  });

  it("distinguishes seated clearance from insertion and links to the one Fit note ahead of a measurement", async () => {
    const result = { ...v2.result, checks: [...(v2.result.checks ?? []), pocket()] };
    const proof = proofOf(result);
    expect(proof.notes).toBe(proofOf(v2.result).notes + 1);
    expect(measurementAdvice(proof)?.param).toBe("width");
    const advice = prepareAdvice(proof);
    expect(advice).toMatchObject({ icon: "note", param: null });
    const lines = proof.groups.flatMap((group) => group.lines).filter((line) => line.key === advice?.line);
    expect(lines).toMatchObject([{
      group: "fit", title: "Check insertion · phone case", summary: S.proof.insertionLip,
      entries: [{ message: pocket().message, status: "warn" }],
    }]);

    const store = await open(<PreparePanel />, { results: { 2: result }, preparation: plates() });
    const state = () => ({ ...store.getState(), canTalk: true, now: 1_000_000 });
    const box = screen.getByTestId("prepare-advice");
    expect(box.textContent).toContain("clearance once seated");
    expect(box.textContent).toContain("Straight insertion is blocked without flex");
    expect(box.textContent).toContain("Test the retaining lip");
    expect(screen.getByRole("link", { name: "Review in Design" }).getAttribute("href")).toBe(`/hotend/p/${PROJECT}/design`);
    expect(prepareVerdict(state())).toMatchObject({ icon: "note", primary: { action: { do: "slice" } } });
    expect(stageMarks(state()).prepare).toBe("attention");
    // Measuring the other sizes doesn't prove the spring action.
    act(() => store.setState({ proven: { 2: reports } }));
    expect(prepareVerdict(state())?.sentence).toBe("Fits on one plate. Check the insertion path.");
    act(() => store.setState({ slice: slice({ offer: OFFER }) }));
    expect(stageMarks(state()).prepare).toBe("attention");
    expect(prepareVerdict(state())).toMatchObject({ icon: "note", quiet: { action: { do: "test-piece" } } });
    act(() => store.setState({ slice: slice({ piece: true }) }));
    expect(screen.queryByTestId("prepare-advice")).toBeNull();
  });

  it("keeps the measured obstruction distinct from the lip when a removable frame is off", () => {
    const check = pocket({ held: { way: "split_frame" }, removable: ["rim"] });
    expect(prepareAdvice(proofOf({ ...v2.result, checks: [check] }))?.text).toBe(S.proof.insertionFrame);
  });

  it("does not infer a blocked insertion from an unknown path, an unrelated warning, or a confirmed alternative", () => {
    for (const check of [
      pocket({}, "pass"), pocket({}, "skipped"), pocket({}, "fail"), pocket({ could_not_run: true }),
      pocket({ kind: "provenance" }), pocket({ fit_class: "slide" }), pocket({ clearance_proven: false }),
      pocket({ path_clear: null }), pocket({ path_clear: true, held: { way: "split_frame" } }),
      pocket({ verified: true }), pocket({ proven: true }), pocket({ goes_on: "goes on by flexing" }),
      pocket({ held: { way: "spring_cuts", bound: { ok: true } } }),
      pocket({ held: { way: "stretch", bound: { state: "passes" } } }),
    ]) {
      const result = { ...v2.result, checks: [...(v2.result.checks ?? []), check] };
      expect(prepareAdvice(proofOf(result))?.icon, JSON.stringify(check)).toBe("question");
    }
  });

  it("keeps a physical shortfall ahead of insertion and guesses without disabling Slice", async () => {
    const checks = (v2.result.checks ?? []).map((check) =>
      check.id === "contract" && (check.data as { requirement?: string }).requirement === "holds_power_strip"
        ? { ...check, data: { ...(check.data as object), met: false, fits_at_most: { x: 114, y: 54, z: 0 } } }
        : check,
    );
    checks.push(pocket());
    const store = await open(<PreparePanel />, { preparation: plates(), results: { 2: { ...v2.result, checks } } });
    expect(screen.getByTestId("prepare-advice").textContent).toContain("114 × 54 mm free, 120 × 60 mm needed");
    expect(screen.getByRole("link", { name: "Review in Design" })).toBeTruthy();
    const state = { ...store.getState(), canTalk: true, now: 1_000_000 };
    expect(prepareVerdict(state)).toMatchObject({ icon: "problem", primary: { action: { do: "slice" } } });
    expect(stageMarks({ ...state, slice: slice() }).prepare).toBe("attention");
  });

  it("lets the test piece speak for itself and restores the advisory for the whole part", async () => {
    const store = await open(<PreparePanel />, { preparation: plates(), slice: slice({ piece: true }) });
    expect(screen.queryByTestId("prepare-advice")).toBeNull();
    expect(stageMarks({ ...store.getState(), now: 0, canTalk: true }).prepare).toBe("attention");
    act(() => store.setState({ slice: slice() }));
    expect(screen.getByTestId("prepare-advice")).toBeTruthy();
  });
});

describe("the Print review of a test piece", () => {
  it("says it is a region of the part, not the whole part, and what share of the time it takes", async () => {
    await open(<PrintPanel />, { slice: slice({ piece: true }), preparation: plates(), review: review(true, "The test piece takes 26 % of the full print's time."), wantReview: true });
    const said = screen.getByTestId("review-test-piece").textContent;
    expect(said).toContain("Test piece: only the camera opening region of 'case', not the whole part.");
    expect(said).toContain("The test piece takes 26 % of the full print's time.");
    // Nothing is blocked: the same button as for any print.
    expect(screen.getByTestId("start-print").textContent).toBe("Start simulated print…");
  });

  it("repeats an incomplete wall check before confirming a print", async () => {
    const store = await open(<PrintPanel />, { slice: slice(), preparation: plates(), review: review(false), wantReview: true });
    const result = store.getState().results[2];
    if (!result) throw new Error("Missing the cable box");
    const checks = [...(result.checks ?? []), {
      id: "min_wall", part: "lid", status: "skipped" as const, severity: "error" as const, data: {}, message: "No opposing surfaces.",
    }];
    act(() => store.setState({ results: { 2: { ...result, checks } } }));
    expect(screen.getByTestId("review-incomplete").textContent).toContain(S.proof.wall.incomplete);
    expect(screen.getByTestId("start-print")).toBeTruthy();
  });

  it("keeps a skipped orientation check visible through slicing and print review", async () => {
    const base = plates();
    if (!base) throw new Error("Missing plates");
    const preparation = {
      ...base,
      checks: [{
        id: "overhangs", part: "case", status: "skipped" as const, severity: "warning" as const,
        data: { overhang_area: 3, faces: [1] }, message: "Could not measure a curved face.",
      }],
    };
    const before = await input({ preparation, slice: null });
    expect(prepareVerdict(before)).toMatchObject({ icon: "note", sentence: S.proof.overhangs.incomplete });
    expect(prepareVerdict({ ...before, slice: slice() })?.icon).toBe("note");
    await open(<><PreparePanel /><PrintPanel /></>, { slice: slice(), preparation, review: review(false), wantReview: true });
    expect(screen.getByTestId("plate-section").textContent).toContain("Could not measure a curved face.");
    expect(screen.getByTestId("review-incomplete").textContent).toContain(S.proof.overhangs.incomplete);
  });

  it("says nothing of a test piece for the whole part", async () => {
    await open(<PrintPanel />, { slice: slice(), preparation: plates(), review: review(false), wantReview: true });
    expect(screen.queryByTestId("review-test-piece")).toBeNull();
  });
});

describe("Prepare", () => {
  it("lists the other test pieces the core would offer, each with its own button", async () => {
    const port = slice({ piece: true });
    port.record.job.test_piece = OFFER.others[0];
    const slice_run = vi.fn(() => Promise.resolve(port));
    await open(<PreparePanel />, { slice: slice({ offer: OFFER }), preparation: plates(), quality: "demo-0.20mm" }, { slice_run: slice_run as never });
    const list = screen.getByTestId("other-test-pieces");
    expect(list.textContent).toContain("USB-C port");
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: S.prepare.testIt }));
      await settled();
    });
    expect(slice_run).toHaveBeenCalledWith(PROJECT, 2, "demo-0.20mm", 1, "port");
    expect(screen.getByTestId("slice-test-piece").textContent).toBe("Test piece: only the USB-C port region of 'case', not the whole part.");
  });
});
