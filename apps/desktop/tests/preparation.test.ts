import { describe, expect, it, vi } from "vitest";
import type { CoreClient, Preparation, PrintJob, PrintReview, SliceOutcome } from "@/lib/core";
import { createHotendStore, currentSlice } from "@/hotend/store";
import { cableBoxClient, PROJECT, settled } from "./cable-box";

function pending<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

const layout = (stamp = 4, version = 2): Preparation => ({
  project_id: PROJECT, version, material_id: "pla", created_at_ms: stamp,
  plates: [{ index: 1 }, { index: 2 }], options: { copies: {}, orientations: {} },
}) as Preparation;

const outcome = (sha = "box", name?: string, stamp = 4): SliceOutcome => ({
  record: {
    project_id: PROJECT, version: 2, profile: "demo-0.20mm", created_at_ms: stamp + 1,
    job: { plate: 1, prepared_at_ms: stamp, test_piece: name ? { name } : null },
  },
  summary: { sha256: sha },
  preparation: layout(stamp),
}) as SliceOutcome;

async function open(answers: Partial<CoreClient>) {
  const client = cableBoxClient({
    preparation_get: (_id, v) => Promise.resolve(layout(4, v)),
    ...answers,
  });
  const store = createHotendStore(client);
  await store.getState().openProject(PROJECT);
  return store;
}

describe("preparation belongs to the selected model and slice request", () => {
  it("drops a late layout even if undo and redo brought the same version back", async () => {
    const old = pending<Preparation>();
    const store = await open({ prepare_run: () => old.promise });
    const work = store.getState().layOut({ copies: { lid: 2 } });
    await store.getState().undo();
    expect(store.getState().preparation?.version).toBe(1);
    expect(store.getState().preparing).toBe(false);
    await store.getState().redoNext();
    old.resolve(layout(5));
    await work;
    expect(store.getState().preparation).toEqual(layout(4, 2));
  });

  it("ignores a previous project's late errors and busy flags after reopening", async () => {
    const first = pending<SliceOutcome>();
    const next = pending<SliceOutcome>();
    const store = await open({ slice_run: vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(next.promise) });
    const previous = store.getState().sliceNow();
    store.getState().closeProject();
    await store.getState().openProject(PROJECT);
    const latest = store.getState().sliceNow();
    first.reject(new Error("obsolete"));
    await previous;
    expect(store.getState()).toMatchObject({ slicing: true, sliceError: null });
    next.resolve(outcome("new"));
    await latest;
    expect(currentSlice(store.getState())?.summary.sha256).toBe("new");
  });

  it("re-lays out when only the printer changes and discards a stale slice", async () => {
    const options = { copies: { lid: 2 }, orientations: { box: "+z" } };
    const old = { ...layout(), printer_id: "bambu-x2d", options };
    const next = { ...layout(8), printer_id: "prusa-mk4s", options };
    const saved = outcome();
    saved.record.job.printer_id = old.printer_id;
    saved.record.job.material = { id: "pla", family: "PLA" };
    const run = vi.fn().mockResolvedValue(next);
    const store = await open({
      preparation_get: async () => old,
      slice_get: async () => saved,
      prepare_run: run,
    });
    await store.getState().enterPrepare("pla", old.printer_id);
    expect(run).not.toHaveBeenCalled();
    expect(currentSlice(store.getState())).not.toBeNull();
    await store.getState().enterPrepare("pla", next.printer_id);
    expect(run).toHaveBeenCalledWith(PROJECT, 2, options);
    expect(store.getState().preparation).toEqual(next);
    expect(currentSlice(store.getState())).toBeNull();
    expect(store.getState().sliceStale).toBe(true);
  });

  it("does not offer the old bed when the new printer refuses preparation", async () => {
    const store = await open({
      preparation_get: async () => ({ ...layout(), printer_id: "bambu-x2d" }),
      prepare_run: vi.fn().mockRejectedValue(new Error("cannot lay out")),
    });
    await store.getState().enterPrepare("pla", "prusa-mk4s");
    expect(store.getState().preparation).toBeNull();
    expect(store.getState().prepareError).not.toBeNull();
    expect(store.getState().preparing).toBe(false);
  });

  it("ignores a late preparation for the previous printer and refuses a reply for a third target", async () => {
    const lookup = pending<Preparation>();
    const original = { ...layout(), printer_id: "bambu-x2d" };
    const wrong = { ...layout(8), printer_id: "bambu-x2d", material_id: "petg" };
    const run = vi.fn().mockResolvedValue(wrong);
    const store = await open({
      preparation_get: vi.fn().mockResolvedValueOnce(original).mockReturnValueOnce(lookup.promise)
        .mockResolvedValueOnce(original).mockResolvedValueOnce(original),
      prepare_run: run,
    });
    const previous = store.getState().enterPrepare("pla", "prusa-mk4s");
    await store.getState().enterPrepare("pla", "bambu-x2d");
    lookup.resolve({ ...layout(5), printer_id: "prusa-mk4s" });
    await previous;
    expect(store.getState().preparation).toEqual(original);
    expect(run).not.toHaveBeenCalled();
    await store.getState().enterPrepare("pla", "prusa-mk4s");
    expect(store.getState().preparation).toBeNull();
    expect(store.getState().prepareError?.message).toContain("different printer or material");
  });

  it("ignores a previous material lookup before it can start a build", async () => {
    const lookup = pending<Preparation>();
    const run = vi.fn();
    const store = await open({
      preparation_get: vi.fn().mockResolvedValueOnce(layout()).mockReturnValueOnce(lookup.promise)
        .mockResolvedValueOnce({ ...layout(8), material_id: "abs" }),
      prepare_run: run,
    });
    const first = store.getState().enterPrepare("petg");
    await store.getState().enterPrepare("abs");
    lookup.resolve(layout(3));
    await first;
    expect(run).not.toHaveBeenCalled();
    expect(store.getState().preparation?.material_id).toBe("abs");
  });

  it("keeps a new layout when an older slice arrives after it", async () => {
    const first = pending<SliceOutcome>();
    const store = await open({ slice_run: () => first.promise, prepare_run: async () => layout(8) });
    const old = store.getState().sliceNow();
    await store.getState().layOut({ orientations: { lid: "-z" } });
    first.resolve(outcome());
    await old;
    expect(store.getState()).toMatchObject({ preparation: layout(8), slice: null, slicing: false });
  });

  it("accepts a new layout returned by a new slice when the brim needs more room", async () => {
    const store = await open({ slice_run: async () => outcome("brim", undefined, 8) });
    await store.getState().sliceNow();
    expect(store.getState().preparation).toEqual(layout(8));
    expect(currentSlice(store.getState())?.summary.sha256).toBe("brim");
  });

  it.each(["quality", "plate"])("ignores slices for a previous %s even when the selection returns", async (change) => {
    const first = pending<SliceOutcome>();
    const store = await open({ slice_run: () => first.promise });
    const old = store.getState().sliceNow();
    if (change === "quality") {
      store.getState().setQuality("fine");
      store.getState().setQuality("demo-0.20mm");
    } else {
      store.getState().setPlate(2);
      store.getState().setPlate(1);
    }
    first.resolve(outcome());
    await old;
    expect(store.getState()).toMatchObject({ slice: null, wantReview: false, slicing: false });
  });

  it("refuses a returned piece which is different from the requested one", async () => {
    const store = await open({ slice_run: async () => outcome("wrong", "camera") });
    expect(await store.getState().sliceTestPiece("port")).toBe(false);
    expect(store.getState().sliceError?.message).toContain("does not match");
    expect(currentSlice(store.getState())).toBeNull();
  });

  it("discards a piece waiting for the whole part when the user switches versions", async () => {
    const whole = pending<SliceOutcome | null>();
    const store = await open({
      slice_run: async () => outcome("test", "port", 9),
      slice_get: vi.fn().mockResolvedValueOnce(null).mockReturnValueOnce(whole.promise).mockResolvedValue(null),
    });
    const test = store.getState().sliceTestPiece("port");
    await settled();
    await store.getState().undo();
    whole.resolve(outcome());
    expect(await test).toBe(false);
    expect(store.getState()).toMatchObject({ preparation: layout(4, 1), slice: null, wholeSlice: null, slicing: false });
  });

  it("does not slice a different revision when a delayed return to the whole part misses", async () => {
    const whole = pending<SliceOutcome | null>();
    const run = vi.fn();
    const store = await open({
      slice_run: run,
      slice_get: vi.fn().mockResolvedValueOnce(null).mockReturnValueOnce(whole.promise).mockResolvedValue(null),
    });
    store.setState({ slice: outcome("test", "port") });
    const goBack = store.getState().showWholePart();
    await store.getState().undo();
    whole.resolve(null);
    await goBack;
    expect(run).not.toHaveBeenCalled();
    expect(store.getState().slice).toBeNull();
  });

  it("never publishes a delayed review for a superseded slice", async () => {
    const reply = pending<PrintReview>();
    const job = { id: "pending", status: "pending", version: 2, slice_sha256: "box" } as PrintJob;
    const store = await open({ print_jobs: async () => [job], print_review: () => reply.promise });
    store.setState({ slice: outcome() });
    const latest = store.getState().reviewAgain();
    await settled();
    store.getState().setQuality("fine");
    reply.resolve({ job } as PrintReview);
    await latest;
    expect(store.getState()).toMatchObject({ review: null, reviewing: false });
  });

  it("does not replace a newer preview if the earlier mesh was slower", async () => {
    const mesh = pending<string>();
    const store = await open({ version_mesh: (_p, v) => v === 1 ? mesh.promise : Promise.resolve("{}") });
    const earlier = store.getState().lookAt(1);
    await store.getState().lookAt(2);
    mesh.resolve("{}");
    await earlier;
    expect(store.getState().look).toBeNull();
  });
});
