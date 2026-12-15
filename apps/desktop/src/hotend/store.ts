// The Hotend module's state, shaped around the facade's own types. Everything it holds
// came from the core; nothing here is a second copy of a decision the core makes. The
// verdicts, marks and sentences are computed from this state by pure functions
// (./verdict.ts), never stored.
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  toApiError,
  type ApiError,
  type Attachment,
  type ChosenPicture,
  type CoreClient,
  type CycleStep,
  type DeliveryChoice,
  type EngineResult,
  type FixRequest,
  type PersonPicture,
  type Preparation,
  type PrepareOptions,
  type PreviewsMode,
  type PrinterInfo,
  type PrintJob,
  type PrintOutcomeInput,
  type PrintReview,
  type ProvenGuess,
  type Project,
  type ProjectDetail,
  type Settings,
  type ShellEvent,
  type PrintRows,
  type SliceOutcome,
  type Version,
} from "@/lib/core";

import { pendingCommands } from "@/lib/core/pending";

import { calibrationState, type CalibrationState } from "./calibration";
import { currentOf, rememberChat, rememberedChat } from "./chats";
import { isMessage, type CycleState } from "./cycle";
import type { PrinterLanView } from "./printerLan";
import { rulesOf, type DimensionRule } from "./formal";
import { duration, sized, weight } from "./format";
import { proofOf, statusLine, type VerdictKind } from "./proof";
import {
  changesProject,
  liveChatOf,
  liveRunOf,
  noteLiveRun,
  reduceRun,
  rememberedRun,
  rememberRun,
  resumeRun,
  startRun,
  withMarks,
  withStepAfter,
  type RunState,
} from "./run";
import { sizeChanges } from "./versions";

/**
 * Where the plate goes from the Print stage. `bambu_studio_project` is no delivery of the
 * print job: it is the editable Bambu Studio project of the plate, which the Print stage
 * makes and hands over on its own (`inspector/ProjectHandOver.tsx`).
 */
export type DeliveryKind = "simulated_printer" | "bambu_connect" | "export_to_folder" | "bambu_studio_project";

export type CardInfo = {
  version: number | null;
  status: { kind: VerdictKind; text: string } | null;
  printing: PrintJob | null;
  /** The jobs that ask for a report now: the printer reported their end, nobody reported yet. */
  asks: readonly string[];
};

/** Whether the window asks a report of this job now (PrintReport's `askedReport`). */
const asksReport = (job: PrintJob) => job.asks_report === true && job.detail.printer_end != null;

/** `again`: no size changed; the version is built again as it is (after a calibration). */
export type Rebuild = { name: string; label: string; unit: string; value: number; since: number; again?: boolean };
export type Refused = { name: string; label: string; unit: string; value: number; still: number; reason: string; rules?: DimensionRule[] };
/** A rebuild that could not run at all: the computer's fault, not the size's. */
export type RebuildError = { name: string; label: string; unit: string; value: number; still: number; error: ApiError };
/** A measurement the maker sent that the run did not build into a new version. */
export type NotApplied = { name: string; value: number; unit?: string };

export const ACTIVE_JOB = new Set(["starting", "printing"]);

export type HotendState = {
  /** Null until the list was read. */
  projects: Project[] | null;
  projectsError: ApiError | null;
  cards: Record<string, CardInfo>;
  printers: PrinterInfo[] | null;
  /** The printer on the local network: linked or not, its link and its latest report. */
  printerLan: PrinterLanView | null;
  /** Print jobs that are starting or printing, in any project, by job id. */
  live: Record<string, PrintJob>;
  /** How many looks of the camera's AI check worth telling each job had, by job id: the
   *  print's pictures are read again when it changes. */
  cameraLooks: Record<string, number>;

  /** The project that is open in the studio. */
  project: ProjectDetail | null;
  /** The engine's result per version of the open project. */
  results: Record<number, EngineResult>;
  /** What the core shows of each version (`print_rows`): its print summary while a slice of
   *  it is current, otherwise its verdict and one row about the slice; `null` when it has
   *  none. Read again each time the project is opened, laid out or sliced. */
  printRows: Record<number, PrintRows | null>;
  /** The guesses of each version a person's own report of a print proves
   *  (`VersionDetail.proven`), read with its rows. */
  proven: Record<number, ProvenGuess[]>;
  /** The text of mesh.json per version. `null` when it could not be read. */
  meshes: Record<number, string | null>;
  /** An older version on the stage, or null for the current one. */
  look: number | null;
  /** Versions undone in this session, for going forward again. */
  redo: number[];
  run: RunState | null;
  /**
   * The run of each project in this session of the window, by project id: a run goes on
   * while the maker is on Home or in another project, and is there again on the way back.
   * `run` is the open project's entry.
   */
  runs: Record<string, RunState>;
  /**
   * The chats of each project, by project id, whose run ended while another chat was
   * shown: each is marked in the chat list until it is shown. Nothing switches by itself.
   */
  unread: Record<string, string[]>;
  /** The reviewer's cycle in progress of each project, by project id (cycle.ts). */
  cycles: Record<string, CycleState>;
  /** Why no review started after the last message of a project, or how it ended before the
   *  first one, in the core's words. */
  noReview: Record<string, { chatId: string; line: string }>;
  /** The message that was sent and is not in the stored conversation yet. */
  sent: string | null;
  /** The maker's last message, for "Try again". */
  lastMessage: string | null;
  /** A message the core refused to start. */
  sendError: ApiError | null;
  /**
   * The pictures of the shown chat (`chat_attachment_list`), with the chat they are of: the
   * waiting ones go with the next typed message. Null until read.
   */
  chatPictures: { projectId: string; chatId: string; list: Attachment[] } | null;
  rebuild: Rebuild | null;
  queued: Record<string, number>;
  refused: Refused | null;
  rebuildError: RebuildError | null;
  notApplied: NotApplied | null;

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

  /**
   * What was measured on this printer, read when a project opens; null for a printer that
   * was never calibrated, undefined until it is read.
   */
  calibration: CalibrationState | null | undefined;

  jobs: PrintJob[];
  /**
   * The layout of the version the newest print is of, when that is not the current
   * version: the Print stage draws the plate that is being printed, not the design as it
   * is now.
   */
  jobPreparation: Preparation | null;
  /** The slice of that version, for the weight of the print; null when the core has none. */
  jobSlice: SliceOutcome | null;
  /**
   * The plate of the layout each job this window started is of, as its review said
   * (`PrintReview.plate`): a job's own record does not say, and its slice may have been
   * replaced since.
   */
  jobPlates: Record<string, number>;
  /** The spools each job this window started draws from: AMS unit and tray, counted from 0. */
  jobSpools: Record<string, { unit: number; tray: number }[]>;
  /** The layer the printer was at when the maker stopped a job in this window. */
  jobStops: Record<string, number | null>;
  delivery: DeliveryKind;
  folder: string | null;
  review: PrintReview | null;
  reviewing: boolean;
  reviewError: ApiError | null;
  /** A sentence under the review after a dialog that started nothing. */
  reviewNote: string | null;
  /** The confirmation dialog is open. */
  confirming: boolean;
  /** The maker asked for a new review although the last job has an outcome. */
  wantReview: boolean;

  /** The last command that failed with nothing more specific to show it. */
  error: ApiError | null;

  loadProjects(): Promise<void>;
  loadPrinters(): Promise<void>;
  createProject(name: string): Promise<Project | null>;
  /** Builds the bundled example as a new project. Null when it failed. */
  openExample(name: string, code: string, note: string): Promise<Project | null>;
  /** Opens the project on the chat the window last showed in it, if it is still there and
   *  not archived, else on its active chat. */
  openProject(projectId: string): Promise<void>;
  /** Shows another chat of the open project: reads it, and writes nothing in the core. */
  showChat(chatId: string): Promise<void>;
  /** Starts a chat from a version of the open project (`chat_create`) and shows it; the
   *  core makes it the active chat. Rejects with the core's refusal (New chat shows it). */
  createChat(fromVersion: number, name: string | null): Promise<void>;
  /** [`createChat`] without a name, from the versions rail or a snapshot: a refusal is the
   *  window's error. */
  newChatFrom(fromVersion: number): Promise<void>;
  /** Renames a chat of the open project (`chat_rename`). Rejects with the core's refusal
   *  (the rename form shows it). */
  renameChat(chatId: string, name: string): Promise<void>;
  /** Archives a chat of the open project, or with `archived` false brings it back
   *  (`chat_archive`). An archived chat that is shown stays shown, read only. A refusal is
   *  the window's error. */
  archiveChat(chatId: string, archived: boolean): Promise<void>;
  closeProject(): void;
  /** `measured` names the size a measurement in the message is for (Sizes, "To measure"). */
  sendMessage(text: string, measured?: NotApplied): Promise<void>;
  /**
   * Sends a report's fix proposal, as the core built it and the person saw it, through the
   * same send; the core checks it is that report's current proposal. Rejects when it was not
   * sent, with the core's refusal.
   */
  askFix(fix: FixRequest): Promise<void>;
  /** Stops the run in progress; during the reviewer's cycle, the cycle. */
  cancelRun(): Promise<void>;
  /** Stops the reviewer's cycle of the open project; true once it has ended. */
  stopCycle(): Promise<boolean>;
  lookAt(version: number | null): Promise<void>;
  useVersion(version: number): Promise<void>;
  /** Reads the open project again: after something outside the store changed it (a snapshot gone back to). */
  reloadProject(): Promise<void>;
  undo(): Promise<void>;
  redoNext(): Promise<void>;
  setSize(name: string, value: number): void;
  /** Builds the current version again as it is: with the printer's calibration of today. */
  rebuildCurrent(): void;
  clearRefused(): void;
  clearNotApplied(): void;

  enterPrepare(materialId: string): Promise<void>;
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

  enterPrint(): Promise<void>;
  setDelivery(kind: DeliveryKind): Promise<void>;
  pickFolder(title: string): Promise<void>;
  reviewAgain(): Promise<void>;
  confirmPrint(): Promise<void>;
  stopPrint(jobId: string): Promise<void>;
  /** Saves the person's report of how a print came out, then reads the jobs and what the
   *  current version's guesses rest on again. A refusal is thrown, with the core's words. */
  recordOutcome(jobId: string, report: PrintOutcomeInput): Promise<void>;
  /** Keeps the sticking settings of a print reported fine as proven, then reads the jobs
   *  again. A refusal is thrown, with the core's words. */
  keepBaseline(jobId: string): Promise<void>;
  /** The person's pictures of a report, oldest first. */
  pictures(reportId: string): Promise<PersonPicture[]>;
  /** Opens the system's picker and adds the picture chosen to the report; `null` when the
   *  person cancelled. A refusal is thrown, with the core's words. */
  addPicture(reportId: string): Promise<PersonPicture[] | null>;
  /** Removes one of a report's pictures; the ones left. */
  removePicture(reportId: string, sha256: string): Promise<PersonPicture[]>;
  /** Reads the pictures of the shown chat. A refusal is thrown, with the core's words. */
  loadChatPictures(): Promise<void>;
  /** Opens the system's picker and adds the picture chosen to the shown chat's next
   *  message; nothing when the person cancelled. A refusal is thrown, with the core's words. */
  attachPicture(): Promise<void>;
  /** Takes a picture off the shown chat's next message. A refusal is thrown. */
  detachPicture(sha256: string): Promise<void>;
  /**
   * Adds a report's picture to the shown chat's next message, after the person confirms in
   * Hotend's own dialog, which names the picture and its report. False when they did not.
   * A refusal is thrown, with the core's words.
   */
  pictureToChat(reportId: string, sha256: string): Promise<boolean>;

  receive(event: ShellEvent): void;
  dismissError(): void;
};

export type HotendStore = StoreApi<HotendState>;

/** How often the core is asked whether a stopped cycle still goes on, when no word of its end
 *  came: longer than the core itself waits for one (STOP_WAIT in review_cycle.rs, twice). */
export const STOP_RECHECK_MS = 45_000;

const EMPTY_PROJECT = {
  project: null,
  results: {},
  printRows: {},
  proven: {},
  meshes: {},
  look: null,
  redo: [],
  run: null,
  sent: null,
  lastMessage: null,
  sendError: null,
  chatPictures: null,
  rebuild: null,
  queued: {},
  refused: null,
  rebuildError: null,
  notApplied: null,
  preparation: null,
  preparing: false,
  prepareError: null,
  plate: 1,
  slice: null,
  sliceStale: false,
  wholeSlice: null,
  slicing: false,
  sliceError: null,
  jobs: [],
  jobPreparation: null,
  jobSlice: null,
  review: null,
  reviewing: false,
  reviewError: null,
  reviewNote: null,
  confirming: false,
  wantReview: false,
} satisfies Partial<HotendState>;

/** The version of the open project with this number. */
export function versionOf(detail: ProjectDetail | null, number: number | null): Version | null {
  if (detail === null || number === null) return null;
  return detail.versions.find((version) => version.number === number) ?? null;
}

/** The slice of the current version, if it still matches the layout and the quality. */
export function currentSlice(state: Pick<HotendState, "slice" | "sliceStale" | "quality" | "project" | "preparation">): SliceOutcome | null {
  const { slice } = state;
  if (!slice || state.sliceStale) return null;
  if (slice.record.version !== currentOf(state.project)) return null;
  if (slice.record.profile !== state.quality) return null;
  if (state.preparation && state.preparation.created_at_ms > slice.record.created_at_ms) return null;
  return slice;
}

/**
 * Where the plate previews come from now: the person's choice (`previews` with
 * `previews_chosen`), or Hotend-made ones until they choose. Null without settings.
 */
export function previewsEffective(settings: Settings | null | undefined): PreviewsMode | null {
  if (!settings) return null;
  return settings.previews_chosen ? (settings.previews ?? "slicer") : "hotend_made";
}

/**
 * True when Hotend-made plate previews are on (`previews`, their effective source) and the
 * slice was made without them, before they were switched on: Bambu Connect cannot import
 * it, and slicing again adds them. A slice records the settings' `previews` it was made
 * with (`job.previews`); an older record that carries the warning `hotend_made_previews`
 * has them too.
 */
export function slicedBeforePreviews(slice: SliceOutcome | null, previews: PreviewsMode | null | undefined): boolean {
  if (!slice || previews !== "hotend_made") return false;
  if (slice.record.job.previews === "hotend_made") return false;
  return !slice.summary.warnings.some((warning) => warning.code === "hotend_made_previews");
}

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

/** The newest job that was sent somewhere, or is waiting for a review. */
export function newestJob(jobs: readonly PrintJob[]): PrintJob | null {
  // A pending job that was withdrawn is `cancelled` without ever having a delivery.
  return jobs.find((job) => !(job.status === "cancelled" && job.delivery === null)) ?? null;
}

/**
 * The version the Print stage shows: the one the print in view is of. A design that was
 * changed while it prints, or after it, does not change what is on the plate.
 */
export function printedVersion(job: PrintJob | null, current: number | null): number | null {
  return job && job.status !== "pending" ? job.version : current;
}

/** True when a failed `parameter_set` says the value is wrong, not that the build could not run. */
export function refusesSize(error: ApiError): boolean {
  if (error.kind === "invalid_input") return true;
  return error.kind === "engine" && (error.code === "model_error" || error.code === "check_error");
}

export function createHotendStore(client: CoreClient): HotendStore {
  return createStore<HotendState>()((set, get) => {
    const fail = (thrown: unknown) => {
      set({ error: toApiError(thrown) });
    };
    const openId = () => get().project?.project.id;
    const isOpen = (projectId: string) => openId() === projectId;
    // The chat being shown in each open project, from the moment it is asked for: a
    // reading of the chat that was shown before, answered late, is then not taken.
    const showing = new Map<string, string>();
    // The chat the window works in for a project: the one it shows, else the one it last
    // showed, else the project's active one, else its first chat (whose id is the project's).
    const chatFor = (projectId: string): string => {
      const open = get().project;
      const asked = showing.get(projectId);
      if (asked !== undefined) return asked;
      if (open?.project.id === projectId) return open.chat.id;
      return rememberedChat(projectId) ?? get().projects?.find((project) => project.id === projectId)?.active_chat ?? projectId;
    };
    const markRead = (projectId: string, chatId: string) => {
      set((state) => {
        const marked = state.unread[projectId] ?? [];
        if (!marked.includes(chatId)) return {};
        const rest = marked.filter((id) => id !== chatId);
        const others = Object.fromEntries(Object.entries(state.unread).filter(([id]) => id !== projectId));
        return { unread: rest.length === 0 ? others : { ...others, [projectId]: rest } };
      });
    };

    // The cycles that ended, so that an answer read before the end does not bring one back,
    // and who waits for an end (stopCycle).
    const endedCycles = new Set<string>();
    let cycleWaiters: { id: string; resolve: () => void }[] = [];
    const without = <T>(record: Record<string, T>, key: string): Record<string, T> =>
      Object.fromEntries(Object.entries(record).filter(([id]) => id !== key));
    const endCycle = (projectId: string, id: string) => {
      endedCycles.add(id);
      set((state) => (state.cycles[projectId]?.id === id ? { cycles: without(state.cycles, projectId) } : {}));
      const done = cycleWaiters.filter((waiter) => waiter.id === id);
      cycleWaiters = cycleWaiters.filter((waiter) => waiter.id !== id);
      for (const waiter of done) waiter.resolve();
    };
    const putCycle = (projectId: string, id: string, chatId: string, step: CycleStep | null) => {
      if (endedCycles.has(id)) return;
      set((state) => {
        const known = state.cycles[projectId];
        const stopping = known?.id === id && known.stopping;
        return { cycles: { ...state.cycles, [projectId]: { id, chatId, step, stopping } }, noReview: without(state.noReview, projectId) };
      });
    };
    // The core's own word on a project's cycle: after the project was opened, and after
    // events were missed.
    const takeCycle = (projectId: string, detail: ProjectDetail) => {
      const going = detail.cycle ?? null;
      const known = get().cycles[projectId];
      if (known && known.id !== going?.cycle_id) endCycle(projectId, known.id);
      if (going) putCycle(projectId, going.cycle_id, going.chat_id, going.step ?? null);
    };

    // Reads whether a project's cycle still goes on, for a stop that gets no word of its end.
    const recheckCycle = async (projectId: string) => {
      const known = get().cycles[projectId];
      if (known === undefined) return;
      takeCycle(projectId, await client.project_get(projectId, known.chatId));
      if (get().cycles[projectId] === undefined && isOpen(projectId)) await refresh(projectId);
    };

    // One way to send a message, for the composer and for a report's fix proposal
    // (`answers`: the report's id). Answers the refusal when it was not sent. A fix proposal
    // is not the maker's typing: until it is sent it touches neither the message the composer
    // takes back nor the chat's send error, so a refusal shows in the offer alone.
    const send = async (text: string, measured: NotApplied | undefined, answers: string | null): Promise<ApiError | null> => {
      const projectId = openId();
      if (projectId === undefined) return null;
      const typed = answers === null;
      const active = currentOf(get().project);
      const spec = measured && active !== null ? get().results[active]?.param_specs?.[measured.name] : undefined;
      measuring = measured ? { ...measured, unit: spec?.unit, projectId, chatId: chatFor(projectId) } : null;
      const cleared = { error: null, look: null, refused: null, rebuildError: null, notApplied: null, noReview: without(get().noReview, projectId) };
      set(typed ? { sent: text, lastMessage: text, sendError: null, ...cleared } : { sent: text, ...cleared });
      const chatId = chatFor(projectId);
      // The pictures waiting in the chat go with a typed message, each in its own form; a
      // fix proposal leaves them for the next one.
      const shown = get().chatPictures;
      const waiting = typed && shown?.projectId === projectId && shown.chatId === chatId ? shown.list.filter((one) => one.waiting) : [];
      const attachments: ChosenPicture[] | null = waiting.length > 0 ? waiting.map(({ sha256, detail }) => ({ sha256, detail })) : null;
      try {
        const { run_id } = await client.message_send(projectId, chatId, text, answers, attachments);
        // The pictures that went no longer wait.
        if (attachments) void readChatPictures(projectId, chatId).catch(fail);
        // A fix that went: "try again" after a failed run sends its text once more.
        if (!typed) set({ lastMessage: text, sendError: null });
        noteLiveRun(projectId, run_id, chatId);
        // The first events may have arrived before this answer did.
        if (get().runs[projectId]?.runId !== run_id) putRun(projectId, startRun(run_id, projectId, chatId));
        return null;
      } catch (thrown) {
        // The message was not sent: the composer takes a typed one back (Conversation.tsx),
        // so that nothing the maker typed is lost.
        measuring = null;
        const error = toApiError(thrown);
        set(typed ? { sent: null, sendError: error } : { sent: null });
        return error;
      }
    };

    // The pictures of a chat, kept while its project is open.
    const readChatPictures = async (projectId: string, chatId: string) => {
      const list = await client.chat_attachment_list(projectId, chatId);
      keepChatPictures(projectId, chatId, list);
    };
    const keepChatPictures = (projectId: string, chatId: string, list: Attachment[]) => {
      if (openId() === projectId) set({ chatPictures: { projectId, chatId, list } });
    };

    // The open project's run and its entry in `runs` are one thing.
    const putRun = (projectId: string, run: RunState | null) => {
      set((state) => {
        const rest = Object.fromEntries(Object.entries(state.runs).filter(([id]) => id !== projectId));
        const runs = run === null ? rest : { ...rest, [projectId]: run };
        return state.project?.project.id === projectId || state.run?.projectId === projectId ? { runs, run } : { runs };
      });
    };
    // The versions a project had when the window last read it, for a run that goes on
    // while the project is closed: what comes after is the run's.
    const seenVersions: Record<string, Set<number>> = {};
    /**
     * A run that was going when the window was loaded again (run.ts, `noteLiveRun`): the
     * core appends the maker's message when a run starts and Hotend's answer when it
     * ends, so a last entry that is the maker's, of the run this session started, with
     * no end remembered, is a run that is still going. The core has no command that
     * says so itself; `run_cancel` answering false corrects a wrong guess (cancelRun).
     */
    const resumed = async (projectId: string, shown: ProjectDetail | null): Promise<RunState | null> => {
      const runId = liveRunOf(projectId);
      if (runId === null) return null;
      // The run's own chat holds its message: the shown one, or read for this.
      const chatId = liveChatOf(projectId);
      const detail = shown?.chat.id === chatId ? shown : await client.project_get(projectId, chatId).catch(() => null);
      if (detail === null) {
        noteLiveRun(projectId, null);
        return null;
      }
      const last = detail.transcript.at(-1);
      const memory = rememberedRun(runId);
      const going =
        last?.run_id === runId &&
        isMessage(last) &&
        !detail.transcript.some((entry) => entry.run_id === runId && !isMessage(entry)) &&
        (memory === null || memory.status === "running");
      if (!going) {
        noteLiveRun(projectId, null);
        return null;
      }
      return resumeRun(runId, projectId, memory, chatId);
    };

    // The measurement the running message carries and the chat it belongs to.
    let measuring: (NotApplied & { projectId: string; chatId: string }) | null = null;
    // True from the first line of `enterPrint` to its end: two calls in one tick must not
    // both propose a job.
    let entering = false;

    let printersAt = 0;
    let printersTimer: ReturnType<typeof setTimeout> | null = null;
    // A linked printer makes Bambu Connect the way preselected, until the person chooses.
    let deliveryChosen = false;
    const readPrinterLan = async () => {
      try {
        const setup = await pendingCommands(client).printer_lan_get();
        set((state) => ({
          printerLan: { linked: setup.linked, link: setup.link ?? state.printerLan?.link ?? null, latest: state.printerLan?.latest ?? null },
        }));
        if (setup.linked && !deliveryChosen && get().delivery === "simulated_printer") set({ delivery: "bambu_connect" });
      } catch {
        // A shell without the printer commands: the simulated printer, as before.
      }
    };
    const readPrinters = async () => {
      printersAt = Date.now();
      void readPrinterLan();
      try {
        set({ printers: await client.printers_list() });
      } catch (thrown) {
        fail(thrown);
      }
    };
    // The printer's layer and bed temperature are not in the job's events: read the
    // printer again, at most twice a second.
    const readPrintersSoon = () => {
      if (printersTimer !== null) return;
      const wait = Math.max(0, 500 - (Date.now() - printersAt));
      printersTimer = setTimeout(() => {
        printersTimer = null;
        void readPrinters();
      }, wait);
    };

    // A version's result changes once at most, when the row of its exported files comes (the
    // `version_files` event); what the core shows of it (its print rows and the
    // guesses a report of a print proves) can change for every version at once. Those views
    // are read with the result, and read again once a failed read dropped them (`forgetViews`).
    const readResult = async (projectId: string, number: number) => {
      if (get().results[number] !== undefined && get().proven[number] !== undefined && isOpen(projectId)) return;
      const detail = await client.version_get(projectId, number);
      if (isOpen(projectId))
        set((state) => ({
          results: { ...state.results, [number]: detail.result },
          printRows: { ...state.printRows, [number]: detail.print_rows ?? null },
          proven: { ...state.proven, [number]: detail.proven ?? [] },
        }));
    };
    const rereadResult = async (projectId: string, number: number) => {
      const detail = await client.version_get(projectId, number).catch(() => null);
      if (detail && isOpen(projectId)) set((state) => ({ results: { ...state.results, [number]: detail.result } }));
    };
    // The rows the core gives for a version now: after a slice or a new layout, what it shows
    // may have changed. A failure leaves the rows as they were.
    const readRows = async (projectId: string, number: number) => {
      const detail = await client.version_get(projectId, number).catch(() => null);
      if (detail && isOpen(projectId))
        set((state) => ({
          printRows: { ...state.printRows, [number]: detail.print_rows ?? null },
          proven: { ...state.proven, [number]: detail.proven ?? [] },
        }));
    };
    // One rule for the views of every held version: replaced whenever they may have changed
    // for all versions at once (a saved report, kept sticking settings, the settings changed
    // while the project was left), so no version shows a claim the core no longer makes.
    // Every version is read first, each read on its own; then the rows and proofs are set in
    // one step from what was read, so the shown version's rows never go blank while the reads
    // run. A version whose read failed is dropped from both, and read again when it is looked
    // at; the failure goes where the store's other read failures go. Never rejects.
    const forgetViews = async (projectId: string) => {
      const asked = (get().project?.versions ?? []).map((version) => version.number);
      const read = await Promise.all(
        asked.map((number) =>
          client.version_get(projectId, number).then(
            (detail) => ({ number, detail }),
            (thrown: unknown) => {
              fail(thrown);
              return { number, detail: null };
            },
          ),
        ),
      );
      if (!isOpen(projectId)) return;
      set((state) => {
        // A version that came after the reads began was read on its own: it stays.
        const later = <T>(map: Record<number, T>): Record<number, T> =>
          Object.fromEntries(Object.entries(map).filter(([number]) => !asked.includes(Number(number))));
        const results = { ...state.results };
        const printRows = later(state.printRows);
        const proven = later(state.proven);
        for (const { number, detail } of read) {
          if (detail === null) continue;
          results[number] = detail.result;
          printRows[number] = detail.print_rows ?? null;
          proven[number] = detail.proven ?? [];
        }
        return { results, printRows, proven };
      });
    };
    const readMesh = async (projectId: string, number: number) => {
      if (get().meshes[number] !== undefined) return;
      let text: string | null;
      try {
        text = await client.version_mesh(projectId, number);
      } catch {
        text = null;
      }
      if (isOpen(projectId)) set((state) => ({ meshes: { ...state.meshes, [number]: text } }));
    };

    const readLayout = async (projectId: string) => {
      const version = currentOf(get().project);
      if (version === null) {
        set({ preparation: null, slice: null, sliceStale: false, wholeSlice: null });
        return;
      }
      const [preparation, slice] = await Promise.all([
        client.preparation_get(projectId, version),
        client.slice_get(projectId, version),
      ]);
      if (!isOpen(projectId) || currentOf(get().project) !== version) return;
      set((state) => ({
        preparation,
        // A slice made in this session stays on screen, marked as changed, when the
        // layout moved on; the core no longer counts it.
        slice: slice ?? (state.slice?.record.version === version ? state.slice : null),
        sliceStale: slice === null && state.slice?.record.version === version,
        wholeSlice: null,
        quality: slice?.record.profile ?? state.quality,
      }));
      // What the core shows of the version follows its layout and slices: read again with
      // them, after the person's step or the assistant's (a slice, a new layout, a run's end).
      await readRows(projectId, version);
    };

    // The mesh and the layout of the version the newest print is of (see `jobPreparation`).
    const readJobView = async (projectId: string) => {
      const job = newestJob(get().jobs);
      const current = currentOf(get().project);
      if (!job || job.status === "pending" || job.version === current) {
        if ((get().jobPreparation !== null || get().jobSlice !== null) && isOpen(projectId)) set({ jobPreparation: null, jobSlice: null });
        return;
      }
      if (get().jobPreparation?.version === job.version) return;
      await readMesh(projectId, job.version);
      const [preparation, slice] = await Promise.all([
        client.preparation_get(projectId, job.version).catch(() => null),
        client.slice_get(projectId, job.version).catch(() => null),
      ]);
      if (isOpen(projectId)) set({ jobPreparation: preparation, jobSlice: slice });
    };

    const readJobs = async (projectId: string) => {
      const jobs = await client.print_jobs(projectId);
      if (isOpen(projectId)) {
        set({ jobs });
        void readJobView(projectId);
      }
      return jobs;
    };

    // Reads the open project again: its versions, the results that are missing, the mesh
    // of the version on the stage. Calls overlap while a run streams; only answers for
    // the open project are kept.
    const refresh = async (projectId: string) => {
      try {
        const before = get().project;
        const chatId = chatFor(projectId);
        const detail = await client.project_get(projectId, chatId);
        // Closed, or another chat asked for since.
        if (!isOpen(projectId) || chatFor(projectId) !== chatId) return;
        const knew = new Set(before?.versions.map((version) => version.number));
        const made = detail.versions.some((version) => !knew.has(version.number));
        const added = detail.versions.filter((version) => !knew.has(version.number)).map((version) => version.number);
        set((state) => ({
          project: detail,
          // A new version ends the trail of undone versions.
          redo: made && before ? [] : state.redo,
        }));
        const live = get().run;
        if (live?.status === "running" && before) putRun(projectId, withMarks(live, added));
        const current = currentOf(detail);
        await Promise.all([
          ...detail.versions.map((version) => readResult(projectId, version.number)),
          ...(current === null ? [] : [readMesh(projectId, current)]),
        ]);
        if (current !== currentOf(before)) {
          set({ plate: 1, review: null, reviewError: null, reviewNote: null, prepareError: null, sliceError: null });
          await readLayout(projectId);
          await readJobView(projectId);
        }
      } catch (thrown) {
        fail(thrown);
      }
    };

    const readCard = async (project: Project) => {
      try {
        const [detail, jobs] = await Promise.all([
          project.current_version === null ? null : client.version_get(project.id, project.current_version),
          client.print_jobs(project.id),
        ]);
        const card: CardInfo = {
          version: project.current_version,
          status: detail ? statusLine(proofOf(detail.result, detail.proven ?? [])) : null,
          printing: jobs.find((job) => ACTIVE_JOB.has(job.status)) ?? null,
          asks: jobs.filter(asksReport).map((job) => job.id),
        };
        set((state) => ({ cards: { ...state.cards, [project.id]: card } }));
      } catch {
        // The card then shows its name and time only.
      }
    };

    // What the project showed after a tool call, for the finished step (./run.ts).
    const describeStep = (toolCallId: string, name: string, knownVersions: number) => {
      const state = get();
      const run = state.run;
      const detail = state.project;
      if (!run || !detail) return;
      const made = detail.versions.filter((version) => version.number > knownVersions).at(-1);
      if (name === "write_model_code" && made) {
        putRun(run.projectId, withStepAfter(run, toolCallId, { version: made.number }));
      } else if (name === "set_parameter" && made) {
        const change = sizeChanges(versionOf(detail, made.parent), made, state.results[made.number])[0];
        putRun(
          run.projectId,
          withStepAfter(run, toolCallId, {
            version: made.number,
            ...(change ? { size: { label: change.label, value: sized(change.to, change.unit) } } : {}),
          }),
        );
      } else if (name === "slice" && state.slice) {
        const grams = state.slice.summary.filament.reduce((sum, use) => sum + use.grams, 0);
        putRun(
          run.projectId,
          withStepAfter(run, toolCallId, {
            slice: { time: duration(state.slice.summary.time_s), grams: weight(grams) },
          }),
        );
      }
    };

    const runSize = async (name: string, value: number, again = false) => {
      const state = get();
      const detail = state.project;
      const current = currentOf(detail);
      if (!detail || current === null) return;
      const projectId = detail.project.id;
      const spec = state.results[current]?.param_specs?.[name];
      const label = spec?.label ?? name;
      const unit = spec?.unit ?? "mm";
      const still = versionOf(detail, current)?.params[name] ?? spec?.default ?? value;
      // A build that starts takes the last refusal with it: one message at a time.
      set({ rebuild: { name, label, unit, value, since: Date.now(), again }, refused: null, rebuildError: null, notApplied: null });
      try {
        const report = await client.parameter_set(projectId, chatFor(projectId), name, value);
        if (!isOpen(projectId)) return;
        if (report.version) {
          set((s) => ({
            results: { ...s.results, [report.version?.number ?? 0]: report.result },
            printRows: { ...s.printRows, [report.version?.number ?? 0]: report.print_rows ?? null },
            look: null,
          }));
          await refresh(projectId);
        } else {
          // Keep the attempted values separate from the current version. This
          // evidence belongs only to the failed rebuild and its refusal card.
          const rules = rulesOf(report.result.checks, state.results[current]?.param_specs).filter((rule) => rule.blocked);
          const reason = report.result.error?.message ?? rules[0]?.summary ?? "";
          set({ refused: { name, label, unit, value, still, reason, ...(rules.length ? { rules } : {}) } });
        }
      } catch (thrown) {
        if (isOpen(projectId)) {
          const error = toApiError(thrown);
          // Only a value the model or the core refuses is the size's fault. A sandbox that
          // cannot start or a core that does not answer is said as what it is.
          if (refusesSize(error)) set({ refused: { name, label, unit, value, still, reason: error.message } });
          else set({ rebuildError: { name, label, unit, value, still, error } });
        }
      } finally {
        if (isOpen(projectId)) {
          const waiting = Object.entries(get().queued);
          const next = waiting[0];
          if (next) {
            set({ queued: Object.fromEntries(waiting.slice(1)) });
            void runSize(next[0], next[1]);
          } else {
            set({ rebuild: null });
          }
        }
      }
    };

    const revert = async (number: number) => {
      const projectId = openId();
      if (projectId === undefined) return false;
      try {
        await client.version_revert(projectId, chatFor(projectId), number);
        set({ look: null, refused: null, rebuildError: null });
        await refresh(projectId);
        return true;
      } catch (thrown) {
        fail(thrown);
        return false;
      }
    };

    const deliveryChoice = (): DeliveryChoice | null => {
      const { delivery, folder } = get();
      if (delivery === "export_to_folder") {
        return folder === null ? null : { kind: "export_to_folder", folder };
      }
      // The project is no delivery of the job: the job is neither reviewed again for it
      // nor confirmed.
      if (delivery === "bambu_studio_project") return null;
      return { kind: delivery };
    };

    // The core refused a review or a confirmation because the version was laid out again
    // since the slice (`slice_changed`), or because the plate's print settings changed
    // since it was sliced (`plan_changed`: another baseline, spool, nozzle or setting),
    // by Hotend's AI or outside this window. The layout and the slice (`slice_get`) are
    // read again, and Prepare offers to slice again.
    const afterRefusal = async (projectId: string, error: ApiError) => {
      if (error.kind !== "print") return;
      if (error.code !== "slice_changed" && error.code !== "plan_changed") return;
      await readLayout(projectId).catch(() => undefined);
    };

    // Makes sure one pending job exists for the current slice, and reads its review.
    const review = async (projectId: string) => {
      const slice = currentSlice(get());
      if (!slice) return;
      set({ reviewing: true, reviewError: null });
      try {
        const jobs = await readJobs(projectId);
        const sha = slice.summary.sha256;
        const pending = jobs.filter((job) => job.status === "pending");
        let job = pending.find((candidate) => candidate.slice_sha256 === sha) ?? null;
        // At most one pending job per project: an older one is withdrawn.
        for (const old of pending) {
          if (old.id !== job?.id) await client.print_cancel(old.id);
        }
        // The job is of the slice in view: of the whole version, or of its test piece.
        job ??= await client.print_propose(projectId, slice.record.version, "", testPieceOf(slice));
        const delivery = deliveryChoice() ?? { kind: "simulated_printer" };
        const answer = await client.print_review(job.id, delivery);
        await readJobs(projectId);
        if (isOpen(projectId)) set({ review: answer });
      } catch (thrown) {
        const error = toApiError(thrown);
        if (isOpen(projectId)) {
          set({ review: null, reviewError: error });
          await afterRefusal(projectId, error);
        }
      } finally {
        if (isOpen(projectId)) set({ reviewing: false });
      }
    };

    return {
      projects: null,
      projectsError: null,
      cards: {},
      printers: null,
      printerLan: null,
      live: {},
      cameraLooks: {},
      runs: {},
      cycles: {},
      noReview: {},
      calibration: undefined,
      jobPlates: {},
      jobSpools: {},
      jobStops: {},
      quality: "demo-0.20mm",
      delivery: "simulated_printer",
      folder: null,
      error: null,
      ...EMPTY_PROJECT,
      unread: {},

      async loadProjects() {
        try {
          const projects = await client.projects_list();
          set({ projects, projectsError: null });
          await Promise.all([
            ...projects.slice(0, 48).map(readCard),
            // A run this session left going in a project says so on its card after a reload.
            ...projects
              .filter((project) => get().runs[project.id] === undefined && liveRunOf(project.id) !== null)
              .map(async (project) => {
                const run = await resumed(project.id, null);
                if (run && get().runs[project.id] === undefined) putRun(project.id, run);
              }),
          ]);
        } catch (thrown) {
          set({ projectsError: toApiError(thrown) });
        }
      },

      loadPrinters: readPrinters,

      async createProject(name) {
        try {
          const project = await client.project_create(name);
          set((state) => ({ projects: [project, ...(state.projects ?? [])] }));
          return project;
        } catch (thrown) {
          fail(thrown);
          return null;
        }
      },

      async openExample(name, code, note) {
        try {
          const project = await client.project_create(name);
          const report = await client.model_build(project.id, project.active_chat, code, {}, note);
          if (!report.version) {
            fail({
              kind: "engine",
              code: "model_error",
              message: report.result.error?.message ?? "The example did not build.",
              next_step: "Open Settings, This computer, and check the modelling engine.",
            } satisfies ApiError);
          }
          return project;
        } catch (thrown) {
          fail(thrown);
          return null;
        }
      },

      async openProject(projectId) {
        if (!isOpen(projectId)) {
          // A run that is going, or one that ended badly, is there again; a run that ended
          // well is in the stored conversation.
          const known = get().runs[projectId];
          const kept = known && ["running", "error", "budget"].includes(known.status) ? known : null;
          set({ ...EMPTY_PROJECT, run: kept });
        }
        // Opened again (back from Settings, say), what the core shows of each version may have
        // changed with the settings: every version's views are read again below and replace
        // the ones held (`forgetViews`), which stay on screen until then.
        try {
          showing.delete(projectId);
          const remembered = rememberedChat(projectId);
          const kept = remembered === null ? null : await client.project_get(projectId, remembered).catch(() => null);
          const detail =
            kept !== null && !kept.chat.archived
              ? kept
              : await client.project_get(projectId, kept?.project.active_chat ?? get().projects?.find((project) => project.id === projectId)?.active_chat ?? projectId);
          showing.set(projectId, detail.chat.id);
          takeCycle(projectId, detail);
          if (detail.chat.id !== remembered) rememberChat(projectId, detail.chat.id);
          markRead(projectId, detail.chat.id);
          const taken = get().run ?? (await resumed(projectId, detail));
          const asked = taken ? (detail.transcript.findLast((entry) => entry.run_id === taken.runId && entry.role === "user")?.text ?? null) : null;
          set((state) => ({
            project: detail,
            run: taken,
            runs: taken ? { ...state.runs, [projectId]: taken } : state.runs,
            lastMessage: state.lastMessage ?? asked,
          }));
          const current = currentOf(detail);
          // What the Proof says of fits depends on whether this printer was measured.
          void client.calibration_get().then(
            (calibration) => {
              set({ calibration: calibrationState(calibration.table) });
            },
            () => undefined,
          );
          await Promise.all([
            forgetViews(projectId),
            ...(current === null ? [] : [readMesh(projectId, current)]),
            readLayout(projectId),
            readJobs(projectId),
          ]);
        } catch (thrown) {
          fail(thrown);
        }
      },

      async showChat(chatId) {
        const projectId = openId();
        if (projectId === undefined || chatFor(projectId) === chatId) return;
        showing.set(projectId, chatId);
        rememberChat(projectId, chatId);
        markRead(projectId, chatId);
        // What was said or refused in the chat shown before stays with it.
        set({ look: null, redo: [], sendError: null, refused: null, rebuildError: null, notApplied: null });
        await refresh(projectId);
      },

      async createChat(fromVersion, name) {
        const projectId = openId();
        if (projectId === undefined) return;
        const chat = await client.chat_create(projectId, fromVersion, name);
        if (!isOpen(projectId)) return;
        showing.set(projectId, chat.id);
        rememberChat(projectId, chat.id);
        markRead(projectId, chat.id);
        set({ look: null, redo: [], sendError: null, refused: null, rebuildError: null, notApplied: null });
        await refresh(projectId);
      },

      async newChatFrom(fromVersion) {
        try {
          await get().createChat(fromVersion, null);
        } catch (thrown) {
          fail(thrown);
        }
      },

      async renameChat(chatId, name) {
        const projectId = openId();
        if (projectId === undefined) return;
        await client.chat_rename(projectId, chatId, name);
        await refresh(projectId);
      },

      async archiveChat(chatId, archived) {
        const projectId = openId();
        if (projectId === undefined) return;
        try {
          await client.chat_archive(projectId, chatId, archived);
          await refresh(projectId);
        } catch (thrown) {
          fail(thrown);
        }
      },

      closeProject() {
        const detail = get().project;
        if (detail) seenVersions[detail.project.id] = new Set(detail.versions.map((version) => version.number));
        if (detail) showing.delete(detail.project.id);
        // `runs` stays: a run does not end because the maker went to Home.
        set({ ...EMPTY_PROJECT });
      },

      async sendMessage(text, measured) {
        await send(text, measured, null);
      },

      async askFix(fix) {
        const refused = await send(fix.message, undefined, fix.report_id);
        if (refused) throw refused;
      },

      async cancelRun() {
        const run = get().run;
        const open = openId();
        if (open !== undefined && get().cycles[open]) {
          await get().stopCycle();
          return;
        }
        if (run?.status !== "running") return;
        putRun(run.projectId, { ...run, stopping: true });
        try {
          const going = await client.run_cancel(run.runId);
          // A run taken up after a reload that the core does not know had ended while
          // nobody listened: the stored project says how.
          if (!going && run.resumed && get().runs[run.projectId]?.runId === run.runId) {
            noteLiveRun(run.projectId, null);
            putRun(run.projectId, null);
            if (isOpen(run.projectId)) {
              set({ sent: null });
              await refresh(run.projectId);
            }
          }
        } catch (thrown) {
          fail(thrown);
        }
      },

      async stopCycle() {
        const projectId = openId();
        const cycle = projectId === undefined ? undefined : get().cycles[projectId];
        if (projectId === undefined || cycle === undefined) return true;
        const mark = (stopping: boolean) => {
          set((state) => {
            const now = state.cycles[projectId];
            return now?.id === cycle.id ? { cycles: { ...state.cycles, [projectId]: { ...now, stopping } } } : {};
          });
        };
        mark(true);
        const ended = new Promise<void>((resolve) => cycleWaiters.push({ id: cycle.id, resolve }));
        try {
          // Not known to the core any more: it ended while nobody listened.
          if (!(await client.run_cancel(cycle.id))) {
            endCycle(projectId, cycle.id);
            if (isOpen(projectId)) await refresh(projectId);
          }
        } catch (thrown) {
          // It may have ended all the same.
          await recheckCycle(projectId).catch(() => undefined);
          if (!endedCycles.has(cycle.id)) {
            cycleWaiters = cycleWaiters.filter((waiter) => waiter.id !== cycle.id);
            mark(false);
            fail(thrown);
            return false;
          }
        }
        // The core ends a stopped cycle within STOP_RECHECK_MS. When no word of it came by
        // then, it is asked: the word may have been lost.
        const asking = setInterval(() => void recheckCycle(projectId).catch(() => undefined), STOP_RECHECK_MS);
        await ended;
        clearInterval(asking);
        return true;
      },

      async lookAt(version) {
        const detail = get().project;
        if (!detail) return;
        const current = currentOf(detail);
        const look = version === current ? null : version;
        if (look !== null) await readMesh(detail.project.id, look);
        set({ look });
      },

      async useVersion(version) {
        await revert(version);
      },

      async reloadProject() {
        const projectId = openId();
        if (projectId === undefined) return;
        set({ look: null, refused: null, rebuildError: null });
        await refresh(projectId);
      },

      async undo() {
        const detail = get().project;
        const current = versionOf(detail, currentOf(detail));
        if (!current || current.parent === null) return;
        const from = current.number;
        if (await revert(current.parent)) set((state) => ({ redo: [...state.redo, from] }));
      },

      async redoNext() {
        const next = get().redo.at(-1);
        if (next === undefined) return;
        if (await revert(next)) set((state) => ({ redo: state.redo.slice(0, -1) }));
      },

      setSize(name, value) {
        if (get().rebuild) {
          // One build at a time; the latest value of each size wins.
          set((state) => ({ queued: { ...state.queued, [name]: value } }));
          return;
        }
        void runSize(name, value);
      },

      rebuildCurrent() {
        const state = get();
        const current = currentOf(state.project);
        const version = versionOf(state.project, current);
        const specs = current === null ? undefined : state.results[current]?.param_specs;
        // The core rebuilds a version when a size is set, to the value it has too.
        const name = Object.keys(version?.params ?? {})[0] ?? Object.keys(specs ?? {})[0];
        if (name === undefined || state.rebuild) return;
        const value = version?.params[name] ?? specs?.[name]?.default;
        if (value === undefined) return;
        void runSize(name, value, true);
      },

      clearRefused() {
        set({ refused: null, rebuildError: null });
      },

      clearNotApplied() {
        set({ notApplied: null });
      },

      async enterPrepare(materialId) {
        const detail = get().project;
        const version = currentOf(detail);
        if (!detail || version === null || get().preparing) return;
        const projectId = detail.project.id;
        const stored = get().preparation;
        if (stored?.version === version && stored.material_id === materialId) return;
        set({ preparing: true, prepareError: null });
        try {
          let preparation = await client.preparation_get(projectId, version);
          if (!preparation || preparation.material_id !== materialId) {
            preparation = await client.prepare_run(projectId, version, stored?.options ?? { copies: {}, orientations: {} });
          }
          if (isOpen(projectId)) set({ preparation });
          await readLayout(projectId);
        } catch (thrown) {
          if (isOpen(projectId)) set({ prepareError: toApiError(thrown) });
        } finally {
          if (isOpen(projectId)) set({ preparing: false });
        }
      },

      async layOut(change) {
        const projectId = openId();
        const stored = get().preparation;
        if (projectId === undefined || !stored || get().preparing) return;
        const options: PrepareOptions = {
          copies: { ...stored.options.copies, ...change.copies },
          orientations: { ...stored.options.orientations, ...change.orientations },
        };
        set({ preparing: true, prepareError: null });
        try {
          const preparation = await client.prepare_run(projectId, stored.version, options);
          if (isOpen(projectId)) {
            set((state) => ({
              preparation,
              plate: Math.min(state.plate, Math.max(1, preparation.plates.length)),
              sliceStale: state.slice !== null,
              review: null,
            }));
            await readRows(projectId, preparation.version);
          }
        } catch (thrown) {
          if (isOpen(projectId)) set({ prepareError: toApiError(thrown) });
        } finally {
          if (isOpen(projectId)) set({ preparing: false });
        }
      },

      setPlate(plate) {
        set({ plate });
      },

      setQuality(profile) {
        set({ quality: profile, review: null });
      },

      async sliceNow() {
        const projectId = openId();
        const version = currentOf(get().project);
        if (projectId === undefined || version === null || get().slicing) return;
        set({ slicing: true, sliceError: null });
        try {
          const slice = await client.slice_run(projectId, version, get().quality, get().plate, null);
          if (isOpen(projectId)) {
            set({ slice, sliceStale: false, wholeSlice: null, preparation: slice.preparation, review: null, wantReview: true });
            await readRows(projectId, slice.record.version);
          }
        } catch (thrown) {
          if (isOpen(projectId)) set({ sliceError: toApiError(thrown) });
        } finally {
          if (isOpen(projectId)) set({ slicing: false });
        }
      },

      async sliceTestPiece(name) {
        const projectId = openId();
        const version = currentOf(get().project);
        if (projectId === undefined || version === null || get().slicing) return false;
        set({ slicing: true, sliceError: null });
        try {
          // The piece has a layout of its own; the version's layout stays in view.
          const slice = await client.slice_run(projectId, version, get().quality, 1, name);
          // The whole part's current slice, if the core holds one: the way back needs no slice.
          const wholeSlice = await client.slice_get(projectId, version).catch(() => null);
          if (isOpen(projectId)) set({ slice, sliceStale: false, wholeSlice, review: null, wantReview: true });
          return true;
        } catch (thrown) {
          if (isOpen(projectId)) set({ sliceError: toApiError(thrown) });
          return false;
        } finally {
          if (isOpen(projectId)) set({ slicing: false });
        }
      },

      async showWholePart() {
        const projectId = openId();
        const version = currentOf(get().project);
        if (projectId === undefined || version === null || get().slicing) return;
        // Asked again: the slice the button named may have gone since (a new layout).
        const whole = await client.slice_get(projectId, version).catch(() => null);
        if (!isOpen(projectId)) return;
        if (whole === null) {
          await get().sliceNow();
          return;
        }
        // The version's own layout never left the view (a test piece has its own).
        set({ slice: whole, sliceStale: false, wholeSlice: null, review: null, wantReview: true });
        await readRows(projectId, whole.record.version);
      },

      async enterPrint() {
        const projectId = openId();
        if (projectId === undefined || entering || get().reviewing || get().confirming) return;
        entering = true;
        try {
          const jobs = await readJobs(projectId);
          void readPrinters();
          const newest = newestJob(jobs);
          if (newest && ACTIVE_JOB.has(newest.status)) return;
          const slice = currentSlice(get());
          if (!slice) return;
          const hasOutcome =
            newest !== null && newest.status !== "pending" && newest.slice_sha256 === slice.summary.sha256;
          if (hasOutcome && !get().wantReview) return;
          if (get().review?.job.slice_sha256 === slice.summary.sha256 && get().review?.job.status === "pending") return;
          await review(projectId);
        } catch (thrown) {
          fail(thrown);
        } finally {
          entering = false;
        }
      },

      async setDelivery(kind) {
        deliveryChosen = true;
        set({ delivery: kind, reviewNote: null });
        const projectId = openId();
        if (projectId !== undefined && deliveryChoice() !== null && get().review) await review(projectId);
      },

      async pickFolder(title) {
        try {
          const folder = await client.folder_pick(title);
          if (folder === null) return;
          set({ folder });
          const projectId = openId();
          if (projectId !== undefined && get().delivery === "export_to_folder") await review(projectId);
        } catch (thrown) {
          fail(thrown);
        }
      },

      async reviewAgain() {
        const projectId = openId();
        if (projectId === undefined) return;
        set({ wantReview: true, reviewNote: null });
        await review(projectId);
      },

      async confirmPrint() {
        const job = get().review?.job;
        const delivery = deliveryChoice();
        const projectId = openId();
        if (!job || !delivery || projectId === undefined || get().confirming) return;
        set({ confirming: true, reviewNote: null, reviewError: null });
        try {
          const answer = await client.print_confirm(job.id, delivery);
          if (!isOpen(projectId)) return;
          if (answer.confirmed) {
            // The plate the review and the confirmation dialog named.
            const plate = get().review?.plate ?? slicedPlate(get().slice);
            const spools = (get().review?.spools ?? []).map((spool) => ({ unit: spool.ams_unit, tray: spool.tray }));
            set((state) => ({
              review: null,
              wantReview: false,
              jobPlates: plate === null ? state.jobPlates : { ...state.jobPlates, [job.id]: plate },
              jobSpools: { ...state.jobSpools, [job.id]: spools },
            }));
            await readJobs(projectId);
            void readPrinters();
          } else {
            set({ reviewNote: "not_confirmed" });
          }
        } catch (thrown) {
          const error = toApiError(thrown);
          if (isOpen(projectId)) {
            set({ reviewError: error, review: null });
            await afterRefusal(projectId, error);
          }
        } finally {
          if (isOpen(projectId)) set({ confirming: false });
        }
      },

      // Only a refusal of the command itself rejects, and reaches the form as a refusal. Once
      // the core has answered, the report or the kept settings are saved: what is read again
      // after it fails like any other read of the store (`fail`), and never as a refusal.
      async recordOutcome(jobId, report) {
        const saved = await client.print_outcome_record(jobId, report);
        const projectId = openId();
        if (projectId === undefined) return;
        // The core answers with the job as it is now: its summary shows even when the jobs
        // cannot be read again.
        if (saved.project_id === projectId) set((state) => ({ jobs: state.jobs.map((known) => (known.id === saved.id ? saved : known)) }));
        await readJobs(projectId).catch(fail);
        await forgetViews(projectId);
      },

      pictures: (reportId) => client.print_picture_list(reportId),
      addPicture: (reportId) => client.print_picture_add(reportId),
      removePicture: (reportId, sha256) => client.print_picture_remove(reportId, sha256),

      async loadChatPictures() {
        const projectId = openId();
        if (projectId === undefined) return;
        await readChatPictures(projectId, chatFor(projectId));
      },
      async attachPicture() {
        const projectId = openId();
        if (projectId === undefined) return;
        const chatId = chatFor(projectId);
        const list = await client.chat_attachment_add(projectId, chatId, null);
        if (list !== null) keepChatPictures(projectId, chatId, list);
      },
      async detachPicture(sha256) {
        const projectId = openId();
        if (projectId === undefined) return;
        const chatId = chatFor(projectId);
        keepChatPictures(projectId, chatId, await client.chat_attachment_remove(projectId, chatId, sha256));
      },
      async pictureToChat(reportId, sha256) {
        const projectId = openId();
        if (projectId === undefined) return false;
        const chatId = chatFor(projectId);
        const list = await client.chat_attachment_add(projectId, chatId, { report_id: reportId, sha256 });
        if (list === null) return false;
        keepChatPictures(projectId, chatId, list);
        return true;
      },

      async keepBaseline(jobId) {
        await client.baseline_keep(jobId);
        const projectId = openId();
        if (projectId === undefined) return;
        await readJobs(projectId).catch(fail);
        await forgetViews(projectId);
      },

      async stopPrint(jobId) {
        // Where the print was when it was stopped: the core's record of a stopped job
        // does not say.
        const layer = get().printers?.[0]?.state?.layer ?? null;
        set((state) => ({ jobStops: { ...state.jobStops, [jobId]: layer } }));
        try {
          await client.print_cancel(jobId);
          const projectId = openId();
          if (projectId !== undefined) await readJobs(projectId);
        } catch (thrown) {
          fail(thrown);
        }
      },

      receive(event) {
        const projectId = openId();
        if (event.channel === "lagged") {
          if (projectId !== undefined) {
            void refresh(projectId).then(() => {
              const detail = get().project;
              if (detail?.project.id === projectId) takeCycle(projectId, detail);
            });
            void readJobs(projectId).catch(fail);
          }
          return;
        }
        if (event.channel === "print") {
          const look = event.event;
          if (look.type === "camera_look") {
            set((state) => ({ cameraLooks: { ...state.cameraLooks, [event.job_id]: (state.cameraLooks[event.job_id] ?? 0) + 1 } }));
            return;
          }
          readPrintersSoon();
          const patch = (job: PrintJob): PrintJob => {
            const change = event.event;
            if (change.type === "status") return change.job;
            if (change.type === "phase") {
              return { ...job, detail: { ...job.detail, phase: change.phase, headline: change.headline } };
            }
            if (change.type === "progress") {
              return {
                ...job,
                detail: { ...job.detail, progress_percent: change.percent, remaining_minutes: change.remaining_minutes },
              };
            }
            if (change.type === "problem") {
              return { ...job, detail: { ...job.detail, problems: [...job.detail.problems, change.problem] } };
            }
            return job;
          };
          const known = get().live[event.job_id] ?? get().jobs.find((job) => job.id === event.job_id);
          if (!known && event.event.type !== "status") {
            // An event of a job this window has not seen: read it once.
            void client.print_status(event.job_id).then((job) => {
              if (ACTIVE_JOB.has(job.status)) set((state) => ({ live: { ...state.live, [job.id]: job } }));
            }, () => undefined);
            return;
          }
          const next = event.event.type === "status" ? event.event.job : known ? patch(known) : null;
          if (!next) return;
          set((state) => {
            const live = Object.fromEntries(Object.entries(state.live).filter(([id]) => id !== next.id));
            if (ACTIVE_JOB.has(next.status)) live[next.id] = next;
            const card = state.cards[next.project_id];
            return {
              live,
              jobs:
                next.project_id === projectId
                  ? state.jobs.some((job) => job.id === next.id)
                    ? state.jobs.map((job) => (job.id === next.id ? next : job))
                    : [next, ...state.jobs]
                  : state.jobs,
              cards: card
                ? {
                    ...state.cards,
                    [next.project_id]: {
                      ...card,
                      printing: ACTIVE_JOB.has(next.status) ? next : null,
                      asks: [...card.asks.filter((id) => id !== next.id), ...(asksReport(next) ? [next.id] : [])],
                    },
                  }
                : state.cards,
            };
          });
          if (next.project_id === projectId) void readJobView(projectId);
          return;
        }
        // A printer's report is the printer status panel's (PrinterStatus.tsx), not a job's.
        if (event.channel === "printer") {
          const status = event.status;
          set((state) => ({ printerLan: state.printerLan ? { ...state.printerLan, latest: status } : state.printerLan }));
          return;
        }
        if (event.channel === "printer_link") {
          const link = event.link;
          set((state) => ({ printerLan: { linked: state.printerLan?.linked ?? false, latest: state.printerLan?.latest ?? null, link } }));
          return;
        }
        // The files of a version were read back: its result has one more row. Read again
        // only where it is held; any other version is read when it is looked at.
        if (event.channel === "version_files") {
          if (event.project_id === projectId && get().results[event.version] !== undefined) void rereadResult(event.project_id, event.version);
          return;
        }
        // The reviewer's cycle. What it says for good is in the stored conversation, which is
        // read again with every step: its first line, its message to the designer, its end.
        if (event.channel === "review_cycle") {
          const { project_id: of, chat_id, cycle_id, step } = event;
          if (step.step === "waiting") {
            endCycle(of, cycle_id);
            // Turned off is the person's own choice: nothing is said about it.
            if (step.why !== "off") set((state) => ({ noReview: { ...state.noReview, [of]: { chatId: chat_id, line: step.line } } }));
            return;
          }
          const before = get().cycles[of]?.step?.step;
          if (step.step === "ended") {
            endCycle(of, cycle_id);
            // Ended before the first review: the conversation has no line of it.
            if (before === "preparing") set((state) => ({ noReview: { ...state.noReview, [of]: { chatId: chat_id, line: step.summary.sentence } } }));
          } else putCycle(of, cycle_id, chat_id, step);
          if (of === projectId && step.step !== "preparing") void refresh(of);
          return;
        }
        // A run event, of the open project or of one the maker has left.
        const of = event.project_id;
        const known = get().runs[of];
        const memory = known?.runId === event.run_id ? null : rememberedRun(event.run_id);
        const run =
          known?.runId === event.run_id
            ? known
            : memory?.status === "running"
              ? resumeRun(event.run_id, of, memory, event.chat_id)
              : startRun(event.run_id, of, event.chat_id);
        const next = reduceRun(run, event.event);
        putRun(of, next);
        if (next.status !== "running") noteLiveRun(of, null);
        if (run.status === "running" && next.status !== "running" && event.chat_id !== chatFor(of)) {
          set((state) => {
            const marked = state.unread[of] ?? [];
            return marked.includes(event.chat_id) ? {} : { unread: { ...state.unread, [of]: [...marked, event.chat_id] } };
          });
        }
        if (!changesProject(event.event)) return;
        const ended = event.event.kind !== "agent";
        if (of !== projectId) {
          // The project is closed: its versions are read for the run's marks, and its card
          // is read again when the run ends.
          void client.project_get(of, event.chat_id).then((detail) => {
            const now = get().runs[of];
            if (now?.runId !== next.runId) return;
            const seen = (seenVersions[of] ??= new Set(detail.versions.map((version) => version.number)));
            const added = detail.versions.map((version) => version.number).filter((number) => !seen.has(number));
            for (const number of added) seen.add(number);
            const marked = withMarks(now, added);
            putRun(of, marked);
            rememberRun(marked);
            if (ended) {
              void readCard(detail.project);
              set((state) => ({
                projects: state.projects?.map((project) => (project.id === of ? detail.project : project)) ?? null,
              }));
            }
          }, () => undefined);
          return;
        }
        const tool = ended ? null : next.tools.findLast((step) => step.state !== "running" && step.after === null);
        const knownVersions = Math.max(0, ...(get().project?.versions.map((version) => version.number) ?? []));
        void refresh(projectId).then(async () => {
          if (tool?.name === "slice" || tool?.name === "propose_print" || ended) {
            await readLayout(projectId).catch(() => undefined);
            await readJobs(projectId).catch(() => undefined);
          }
          if (tool) describeStep(tool.id, tool.name, knownVersions);
          if (ended && get().run?.runId === next.runId) {
            const carried = measuring;
            measuring = null;
            // A new version alone proves nothing. Check that this chat's final
            // saved result actually uses the number, unit and measured source.
            const number = currentOf(get().project);
            const result = number === null ? undefined : get().results[number];
            const spec = carried && result?.param_specs?.[carried.name];
            const applied = carried && spec && spec.provenance === "measured" && spec.unit === carried.unit &&
              (result?.params?.[carried.name] ?? spec.default) === carried.value;
            const rejected = carried && carried.projectId === projectId && carried.chatId === chatFor(projectId) && !applied;
            set({ sent: null, notApplied: rejected ? {
              name: carried.name, value: carried.value, ...(spec?.provenance !== "guessed" ? { unit: carried.unit } : {}),
            } : null });
          }
          const done = get().run;
          if (done?.runId !== next.runId) return;
          rememberRun(done);
          // A run taken up after a reload has only the end of its text: once it has ended
          // well the stored conversation, which has all of it, is what is drawn.
          if (ended && done.resumed && (done.status === "done" || done.status === "cancelled")) putRun(projectId, null);
        });
      },

      dismissError() {
        set({ error: null });
      },
    };
  });
}
