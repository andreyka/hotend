// Preparation, slicing and moving between a region test and the whole part.
// The store remains the only source of UI state. Requests own their own busy
// flags and results, including when a version is closed and then reopened.
import {
  toApiError,
  type ApiError,
  type CoreClient,
  type Preparation,
  type PrintReview,
  type PrintRows,
  type ProjectDetail,
  type ProvenGuess,
  type SliceOutcome,
} from "@/lib/core";
import { currentOf } from "./chats";

type Actions = {
  enterPrepare(materialId: string, printerId?: string): Promise<void>;
  layOut(change: { copies?: Record<string, number>; orientations?: Record<string, string> }): Promise<void>;
  setPlate(plate: number): void;
  setQuality(profile: string): void;
  sliceNow(): Promise<void>;
  /** Slices the version's test piece `name` (a region of a part, laid out on its own) and
   *  puts it in view; true when it was sliced. */
  sliceTestPiece(name: string): Promise<boolean>;
  /** From a test piece back to the whole part: its current slice when the core holds one,
   *  shown without slicing; otherwise the whole part is sliced. */
  showWholePart(): Promise<void>;
};

export type PreparationState = Actions & {
  preparation: Preparation | null;
  preparing: boolean;
  prepareError: ApiError | null;
  /** The plate on the stage, from 1. */
  plate: number;
  quality: string;
  slice: SliceOutcome | null;
  /** The layout changed after `slice` was made. */
  sliceStale: boolean;
  /** While a test piece's slice is in view: the current slice of the whole version the core
   *  holds (`slice_get`), to go back to without slicing; null when it holds none. */
  wholeSlice: SliceOutcome | null;
  slicing: boolean;
  sliceError: ApiError | null;
};

// Only the capabilities and state this controller needs. It has no access to
// settings, printer credentials, print submission or confirmation.
type PreparationClient = Pick<CoreClient, "prepare_run" | "preparation_get" | "slice_run" | "slice_get" | "version_get">;
type State = PreparationState & {
  project: ProjectDetail | null;
  printRows: Record<number, PrintRows | null>;
  proven: Record<number, ProvenGuess[]>;
  review: PrintReview | null;
  reviewError: ApiError | null;
  wantReview: boolean;
};
type Apply = (change: Partial<State> | ((state: State) => Partial<State>)) => void;

export const emptyPreparation = {
  preparation: null,
  preparing: false,
  prepareError: null,
  plate: 1,
  slice: null,
  sliceStale: false,
  wholeSlice: null,
  slicing: false,
  sliceError: null,
} satisfies Partial<PreparationState>;

/** The test piece a slice is of (`job.test_piece`), by name; null for a slice of the whole
 *  version. */
export function testPieceOf(slice: SliceOutcome | null): string | null {
  return slice?.record.job.test_piece?.name ?? null;
}

/**
 * The plate of the version's layout a slice is of, from 1, as the core recorded it when
 * it sliced; null without a slice. Never the plate that happens to be on the stage.
 */
export function slicedPlate(slice: SliceOutcome | null): number | null {
  return slice?.record.job.plate ?? null;
}

/** The slice of the current version, if it still matches the layout and the quality. */
export function currentSlice(state: Pick<State, "slice" | "sliceStale" | "quality" | "project" | "preparation">): SliceOutcome | null {
  const { slice } = state;
  if (!slice || state.sliceStale) return null;
  if (slice.record.project_id !== state.project?.project.id || slice.record.version !== currentOf(state.project)) return null;
  if (!testPieceOf(slice) && state.preparation && state.preparation.created_at_ms !== slice.record.job.prepared_at_ms) return null;
  if (slice.record.profile !== state.quality) return null;
  if (state.preparation && state.preparation.created_at_ms > slice.record.created_at_ms) return null;
  return slice;
}

export function createPreparationController(
  client: PreparationClient,
  set: Apply,
  get: () => State,
) {
  // A layout invalidates pending slices. Profile and plate choices invalidate
  // pending slices only. Older completions never clear a later request's spinner.
  let layoutGeneration = 0;
  let sliceGeneration = 0;
  let readGeneration = 0;
  let preparingMaterial: string | null = null;
  let preparingPrinter: string | undefined;

  function invalidate() {
    layoutGeneration++;
    sliceGeneration++;
    readGeneration++;
  }

  function target() {
    const detail = get().project;
    const version = currentOf(detail);
    if (!detail || version === null) return null;
    const project = detail.project.id;
    const chat = detail.chat.id;
    const current = () => {
      const now = get().project;
      return now?.project.id === project && now.chat.id === chat && currentOf(now) === version;
    };
    return { project, version, current };
  }

  // The print rows and proven sizes can change with the layout, even without a new version.
  async function readRows(project: string, version: number, current: () => boolean) {
    const detail = await client.version_get(project, version).catch(() => null);
    if (detail && current()) {
      set((state) => ({
        printRows: { ...state.printRows, [version]: detail.print_rows ?? null },
        proven: { ...state.proven, [version]: detail.proven ?? [] },
      }));
    }
  }

  async function readLayout(projectId: string) {
    const dest = target();
    if (!dest || dest.project !== projectId || get().slicing || get().preparing) return;
    const read = ++readGeneration;
    const current = () => read === readGeneration && dest.current();
    const selection = sliceGeneration;
    try {
      const [layout, slice] = await Promise.all([
        client.preparation_get(projectId, dest.version),
        client.slice_get(projectId, dest.version),
      ]);
      if (!current()) return;
      showLayout(layout, slice, selection === sliceGeneration);
      await readRows(projectId, dest.version, current);
    } catch (error) {
      if (current()) throw error;
    }
  }

  function showLayout(preparation: Preparation | null, slice: SliceOutcome | null, restoreProfile: boolean) {
    set((state) => {
      // A slice made in this session can still be shown as outdated after a layout change.
      const shown = slice ?? state.slice;
      const changed = shown?.summary.sha256 !== state.slice?.summary.sha256 || !slice;
      return {
        preparation,
        slice: shown,
        sliceStale: slice === null && shown !== null,
        wholeSlice: null,
        quality: restoreProfile && slice ? slice.record.profile : state.quality,
        ...(changed ? { review: null } : {}),
      };
    });
  }

  async function prepare(material: string | null, printer?: string, change?: Parameters<Actions["layOut"]>[0]) {
    const dest = target();
    const stored = get().preparation;
    if (!dest || (change && !stored)) return;
    const wantedMaterial = material ?? stored?.material_id ?? null;
    const wantedPrinter = change ? stored?.printer_id : printer;
    const matches = (layout: Preparation) =>
      layout.material_id === wantedMaterial && (wantedPrinter === undefined || layout.printer_id === wantedPrinter);
    if (get().preparing && preparingMaterial === wantedMaterial && preparingPrinter === wantedPrinter) return;
    if (!change && stored?.version === dest.version && matches(stored) && !get().preparing) return;
    if (change && (stored?.version !== dest.version || get().preparing)) return;

    invalidate();
    preparingMaterial = wantedMaterial;
    preparingPrinter = wantedPrinter;
    // If the new printer refuses the layout, the old plate must not remain actionable.
    if (!change && stored && !matches(stored)) showLayout(null, null, false);
    const generation = layoutGeneration;
    const selection = sliceGeneration;
    const current = () => generation === layoutGeneration && dest.current();
    const { project, version } = dest;
    set({ preparing: true, prepareError: null, slicing: false, sliceError: null });
    const accept = (layout: Preparation) => {
      if (!current()) return false;
      if (matches(layout)) return true;
      // Settings may have changed in another client while the layout was being built.
      showLayout(null, null, false);
      set({ prepareError: {
        kind: "internal",
        message: "The returned layout uses a different printer or material.",
        next_step: "Check the printer and material in Settings, then prepare again.",
      } });
      return false;
    };
    try {
      if (change && stored) {
        const options = {
          copies: { ...stored.options.copies, ...change.copies },
          orientations: { ...stored.options.orientations, ...change.orientations },
        };
        const layout = await client.prepare_run(project, version, options);
        if (!accept(layout)) return;
        showLayout(layout, null, false);
        set({ plate: Math.min(get().plate, Math.max(1, layout.plates.length)) });
      } else {
        let layout = await client.preparation_get(project, version);
        if (!current()) return;
        if (!layout || !matches(layout)) {
          layout = await client.prepare_run(project, version, stored?.options ?? layout?.options ?? { copies: {}, orientations: {} });
          if (!accept(layout)) return;
        }
        const slice = await client.slice_get(project, version);
        if (!current()) return;
        const compatible = slice?.record.job.printer_id === layout.printer_id &&
          slice?.record.job.material?.id === layout.material_id;
        showLayout(layout, compatible ? slice : null, !stored && selection === sliceGeneration);
      }
      await readRows(project, version, current);
    } catch (error) {
      if (current()) set({ prepareError: toApiError(error) });
    } finally {
      if (generation === layoutGeneration) set({ preparing: false });
    }
  }

  // All three actions share one selection. A piece is laid out on its own
  // plate, so it must never replace the layout of the whole version.
  async function slice(piece: string | null, restoreWhole = false): Promise<boolean> {
    const dest = target();
    if (!dest || get().slicing || get().preparing) return false;
    const { project, version } = dest;
    const { quality, plate, preparation } = get();
    const selected = piece === null ? plate : 1;
    const generation = ++sliceGeneration;
    readGeneration++;
    const current = () =>
      generation === sliceGeneration && dest.current() && get().quality === quality && get().plate === plate;
    const unchanged = () => current() && get().preparation === preparation;
    const matches = (outcome: SliceOutcome, name: string | null, fresh = false) => {
      const { record } = outcome;
      // Slicing can legitimately lay out the plate again, e.g. for a larger brim.
      // Only the paired layout returned with a new slice can advance this timestamp.
      const layout = record.job.prepared_at_ms;
      if (outcome.preparation && outcome.preparation.created_at_ms !== layout) return false;
      if (name === null && preparation && layout !== preparation.created_at_ms &&
          !(fresh && outcome.preparation && layout > preparation.created_at_ms)) return false;
      return record.project_id === project && record.version === version &&
        record.profile === quality && record.job.plate === (name === null ? plate : 1) &&
        (record.job.test_piece?.name ?? null) === name;
    };
    set({ slicing: true, sliceError: null });
    try {
      const cached = restoreWhole ? await client.slice_get(project, version).catch(() => null) : null;
      if (!unchanged()) return false;
      const made = cached && matches(cached, null)
        ? cached
        : await client.slice_run(project, version, quality, selected, piece);
      if (!unchanged()) return false;
      if (!matches(made, piece, made !== cached)) {
        set({ sliceError: { kind: "internal", message: "The returned slice does not match this selection.", next_step: "Slice again." } });
        return false;
      }
      const whole = piece === null ? null : await client.slice_get(project, version).catch(() => null);
      if (!unchanged()) return false;
      set({
        slice: made,
        slicing: false,
        sliceStale: false,
        wholeSlice: whole && matches(whole, null) ? whole : null,
        ...(piece === null && made !== cached ? { preparation: made.preparation } : {}),
        review: null,
        reviewError: null,
        wantReview: true,
      });
      if (piece === null) await readRows(project, version, current);
      return current();
    } catch (error) {
      if (unchanged()) set({ sliceError: toApiError(error) });
      return false;
    } finally {
      if (generation === sliceGeneration) set({ slicing: false });
    }
  }

  const actions: Actions = {
    enterPrepare: (material, printer) => prepare(material, printer),
    layOut: (change) => prepare(null, undefined, change),
    setPlate(plate) {
      if (plate === get().plate) return;
      sliceGeneration++;
      set({ plate, slicing: false, sliceError: null });
    },
    setQuality(quality) {
      if (quality === get().quality) return;
      sliceGeneration++;
      set({ quality, review: null, slicing: false, sliceError: null });
    },
    async sliceNow() { await slice(null); },
    sliceTestPiece: (piece) => slice(piece),
    async showWholePart() { await slice(null, true); },
  };
  return { actions, invalidate, readLayout };
}
