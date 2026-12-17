// The verdict bar and the marks on the stage switch (DESIGN_SPEC 3.3, 3.4): pure
// functions of the project's state. Rows are tried top to bottom; the first that matches
// wins. Nothing here is stored.
import type { PreviewsMode, PrintJob } from "@/lib/core";

import { currentOf } from "./chats";
import { clock, duration, sized, weight } from "./format";
import { handoffDetail } from "./handoff";
import { proofOf, reviewChecks, verdictKind, type Proof } from "./proof";
import { workLine } from "./run";
import { ACTIVE_JOB, currentSlice, newestJob, slicedBeforePreviews, slicedPlate, versionOf, type HotendState } from "./store";
import { S } from "./strings";

export type Stage = "design" | "prepare" | "print";
export type Mark = "none" | "busy" | "problem" | "measure" | "attention" | "done" | "sim";
export type VerdictIcon = "none" | "busy" | "ok" | "note" | "problem" | "question" | "history" | "sim";

export type VerdictAction =
  | { do: "open-settings" }
  | { do: "export-step" }
  | { do: "open-example" }
  | { do: "stop" }
  | { do: "look-current" }
  | { do: "use-version"; version: number }
  | { do: "undo-change" }
  | { do: "dismiss-refused" }
  | { do: "send-again" }
  | { do: "open-slicer" }
  | { do: "ask-fix" }
  | { do: "show-me" }
  | { do: "measure" }
  | { do: "read-note" }
  | { do: "go"; stage: Stage }
  | { do: "slice" }
  | { do: "test-piece"; name: string }
  | { do: "whole-part" }
  | { do: "plate"; plate: number }
  | { do: "review-again" };

export type Verdict = {
  icon: VerdictIcon;
  sentence: string;
  /** `calm` draws the button as an outline: the way on, but not what the stage is for. */
  primary?: { label: string; action: VerdictAction; calm?: boolean };
  quiet?: { label: string; action: VerdictAction };
  /** What a click on the sentence scrolls the inspector to. */
  about?: "problem" | "measure" | "note";
};

export type VerdictInput = Pick<
  HotendState,
  | "project"
  | "results"
  | "look"
  | "run"
  | "rebuild"
  | "refused"
  | "rebuildError"
  | "preparation"
  | "preparing"
  | "prepareError"
  | "plate"
  | "quality"
  | "slice"
  | "sliceStale"
  | "wholeSlice"
  | "slicing"
  | "sliceError"
  | "jobs"
  | "review"
  | "reviewing"
  | "reviewError"
  | "confirming"
  | "wantReview"
  | "printers"
> & {
  /** The guesses of each version a person's own report of a print proves (the store's
   *  `proven`): the verdict counts the guesses the Proof list counts. */
  proven?: HotendState["proven"];
  /** A provider is chosen and has its key. */
  canTalk: boolean;
  /** The maker's last message was stopped before Hotend built anything. */
  stoppedEmpty?: boolean;
  /** Milliseconds, for "taking longer than usual" and the waiting clock. */
  now: number;
  /** The settings' `previews`: a slice made without Hotend-made previews while they are on is outdated. */
  previews?: PreviewsMode | null;
};

function current(input: VerdictInput): { number: number | null; proof: Proof } {
  const number = currentOf(input.project);
  const proven = number === null ? [] : (input.proven?.[number] ?? []);
  return { number, proof: proofOf(number === null ? null : input.results[number], proven) };
}

function running(input: VerdictInput): Verdict | null {
  const run = input.run;
  if (run?.status !== "running") return null;
  return {
    icon: "busy",
    sentence: S.verdict.working(workLine(run).replace(/…$/, "")),
    primary: { label: run.stopping ? S.verdict.stopping : S.verdict.stop, action: { do: "stop" } },
  };
}

export function designVerdict(input: VerdictInput): Verdict | null {
  const { number, proof } = current(input);
  const busy = running(input);
  if (number === null) {
    if (busy) return busy;
    if (!input.canTalk) {
      return {
        icon: "none",
        sentence: S.verdict.noKey,
        primary: { label: S.verdict.openSettings, action: { do: "open-settings" } },
        quiet: { label: S.verdict.openExample, action: { do: "open-example" } },
      };
    }
    if (input.stoppedEmpty) {
      return { icon: "none", sentence: S.verdict.stoppedEmpty, primary: { label: S.verdict.sendItAgain, action: { do: "send-again" } } };
    }
    return null;
  }
  if (busy) return busy;
  if (input.rebuild) {
    const slow = input.now - input.rebuild.since > 10_000;
    const value = sized(input.rebuild.value, input.rebuild.unit);
    // The news comes first: a sentence that runs out of room loses its end.
    const sentence = input.rebuild.again ? S.verdict.rebuildingAgain : S.verdict.rebuilding(input.rebuild.label, value);
    return { icon: "busy", sentence: slow ? S.verdict.slow(sentence) : sentence };
  }
  const total = input.project?.versions.length ?? 0;
  if (input.look !== null) {
    return {
      icon: "history",
      sentence: S.verdict.looking(input.look, total),
      primary: { label: S.verdict.backTo(number), action: { do: "look-current" } },
      quiet: { label: S.verdict.use(input.look), action: { do: "use-version", version: input.look } },
    };
  }
  if (input.refused) {
    const { label, unit, value, still } = input.refused;
    // The row under the size says why; "OK" puts the verdict back to what the part is.
    return {
      icon: "problem",
      sentence: S.verdict.refused(label, sized(value, unit), sized(still, unit)),
      quiet: { label: S.verdict.ok, action: { do: "dismiss-refused" } },
    };
  }
  if (input.rebuildError) {
    // The size is not what failed: the computer or the core is. The row under "Estimates"
    // says what and what to do.
    const { unit, still } = input.rebuildError;
    return {
      icon: "problem",
      sentence: S.verdict.rebuildFailed(sized(still, unit)),
      quiet: { label: S.verdict.ok, action: { do: "dismiss-refused" } },
      about: "measure",
    };
  }
  const version = versionOf(input.project, number);
  const kind = verdictKind(proof, true);
  if (kind === "problems") {
    const { firstProblem: first, actionableProblems: count } = proof;
    // A requirement that is not met says what is missing: "will not fit: 114 × 54 mm is free…".
    const title = first?.title ?? "";
    if (version?.origin === "set_parameter" && version.parent !== null) {
      const parent = versionOf(input.project, version.parent);
      const changed = Object.entries(version.params).find(([name, value]) => parent?.params[name] !== value);
      const spec = changed ? input.results[number]?.param_specs?.[changed[0]] : undefined;
      // The size is to blame only for a problem it made: one that was there before the
      // change is not undone by undoing it.
      const before = input.results[version.parent];
      if (changed && spec && before !== undefined && proofOf(before).actionableProblems < count) {
        return {
          icon: "problem",
          sentence: S.verdict.sizeProblem(spec.label, sized(changed[1], spec.unit), count, title),
          primary: { label: S.verdict.undo, action: { do: "undo-change" } },
          quiet: { label: S.verdict.askFix, action: { do: "ask-fix" } },
          about: "problem",
        };
      }
    }
    return {
      icon: "problem",
      sentence: proof.printerOnlyBlock ? S.verdict.printerProblem(title)
        : count === 1 && first?.verdict ? first.verdict : S.verdict.problem(count, title),
      primary: { label: S.verdict.askFix, action: { do: "ask-fix" } },
      // "Show me" where there is a place to show; a part that is too small has none.
      ...(count === 1 && first?.verdict ? {} : { quiet: { label: S.verdict.showMe, action: { do: "show-me" } as VerdictAction } }),
      about: "problem",
    };
  }
  if (proof.firstProblem?.viewingOnly) {
    return {
      icon: "note",
      sentence: proof.firstProblem.title,
      primary: { label: S.project.exportStep, action: { do: "export-step" } },
      quiet: proof.incomplete.length > 0 ? { label: S.verdict.reviewChecks, action: { do: "read-note" } }
        : proof.toMeasure > 0 ? { label: S.verdict.reviewEstimates, action: { do: "measure" } } : undefined,
      about: "problem",
    };
  }
  if (kind === "measure" && proof.incomplete.length === 0 && proof.shown > 0) {
    // Preparation keeps the saved estimates. Editing one is always optional.
    const first = proof.guesses[0];
    return {
      icon: "question",
      sentence: first?.value ? S.verdict.firstGuess(first.label, first.value, proof.toMeasure) : S.verdict.guesses(proof.toMeasure),
      primary: { label: S.verdict.prepareEstimates, action: { do: "go", stage: "prepare" } },
      quiet: { label: S.verdict.reviewEstimates, action: { do: "measure" } },
      about: "measure",
    };
  }
  if (kind === "notes" || kind === "measure") {
    if (proof.shown === 0) return { icon: "note", sentence: S.proof.noChecks, about: "note" };
    const incomplete = proof.incomplete[0];
    if (incomplete) {
      return {
        icon: "note",
        sentence: proof.incomplete.length === 1 ? incomplete.title : S.proof.incomplete,
        primary: { label: S.verdict.reviewChecks, action: { do: "read-note" } },
        quiet: { label: S.verdict.prepareAnyway, action: { do: "go", stage: "prepare" } },
        about: "note",
      };
    }
    return {
      icon: "note",
      sentence: proof.notes === 0 ? S.proof.incomplete : S.verdict.readyNotes(proof.notes),
      primary: { label: S.verdict.prepare, action: { do: "go", stage: "prepare" } },
      ...(proof.notes > 0 ? { quiet: { label: S.verdict.readIt, action: { do: "read-note" } as VerdictAction } } : {}),
      about: "note",
    };
  }
  return {
    icon: "ok",
    sentence: S.verdict.ready,
    primary: { label: S.verdict.prepare, action: { do: "go", stage: "prepare" } },
  };
}

function noSlicer(input: VerdictInput): boolean {
  const error = input.sliceError;
  if (!error) return false;
  return error.kind === "not_configured" || (error.kind === "slicer" && error.code === "slicer_not_installed");
}

/**
 * One sentence of the window's own for a slice that failed, by the core's code, and what
 * the core itself said, which belongs in the Slice section and never in the verdict bar.
 */
export function sliceFailure(input: Pick<VerdictInput, "sliceError">): { sentence: string; said: string; code: string | null } | null {
  const error = input.sliceError;
  if (!error) return null;
  const code = "code" in error ? error.code : null;
  return { sentence: (code && S.prepare.sliceFailed[code]) || S.prepare.sliceFailedPlain, said: error.message, code };
}

/** True for a slice made by the stand-in slicer: its numbers are rough (DESIGN_SPEC 11). */
export function standInSlice(slice: VerdictInput["slice"]): boolean {
  return slice?.summary.warnings.some((warning) => warning.code === "fake_slicer") ?? false;
}

/** How many plates the layout needs, and which one the slice in view is of. */
export function platesOf(input: Pick<VerdictInput, "preparation" | "plate" | "slice">): { count: number; sliced: number } {
  return { count: input.preparation?.plates.length ?? 1, sliced: slicedPlate(input.slice) ?? input.plate };
}

export function sliceTotals(input: Pick<VerdictInput, "slice">): { time: string; grams: string } | null {
  const summary = input.slice?.summary;
  if (!summary) return null;
  const grams = summary.filament.reduce((sum, use) => sum + use.grams, 0);
  return { time: duration(summary.time_s), grams: weight(grams) };
}

/** A plate may fit even when the design does not. Only the whole model gets
 * this reminder. A region sliced to try a fit has its own verdict. */
export function prepareAdvice(proof: Proof) {
  const unmet = proof.unmet[0];
  if (unmet) {
    return {
      icon: "problem" as const,
      text: unmet.verdict ?? unmet.summary ?? unmet.title,
      param: null,
      line: unmet.key,
    };
  }
  const insertion = proof.groups.find((group) => group.id === "fit")?.lines.find((line) => line.checkInsertion);
  if (insertion) {
    return { icon: "note" as const, text: insertion.summary ?? insertion.title, param: null, line: insertion.key };
  }
  return measurementAdvice(proof);
}

/** Design's review action always targets an estimate, even with a fit note in Prepare. */
export function measurementAdvice(proof: Proof) {
  const first = proof.guesses[0];
  if (!first) return null;
  return {
    icon: "question" as const,
    text: first.value ? S.verdict.firstGuess(first.label, first.value, proof.toMeasure) : first.label,
    param: first.param,
    line: first.line,
  };
}

/** Prepare and Print direct the maker to the same checks in Design. */
export function blockingMessage(proof: Proof): string {
  return proof.printerOnlyBlock ? S.verdict.printerBlock : S.verdict.fixFirst(proof.blocking);
}

export function prepareVerdict(input: VerdictInput): Verdict | null {
  const busy = running(input);
  if (busy) return busy;
  const { number, proof } = current(input);
  if (number === null) {
    return { icon: "none", sentence: S.verdict.nothingToPrepare, primary: { label: S.verdict.goDesign, action: { do: "go", stage: "design" } } };
  }
  if (proof.blocking > 0) {
    return {
      icon: "problem",
      sentence: blockingMessage(proof),
      primary: { label: S.verdict.goDesign, action: { do: "go", stage: "design" } },
    };
  }
  if (input.preparing || (!input.preparation && !input.prepareError)) {
    return { icon: "busy", sentence: S.verdict.layingOut };
  }
  if (input.prepareError) return { icon: "problem", sentence: input.prepareError.message };
  const unplaced = input.preparation?.unplaced[0];
  if (unplaced) return { icon: "problem", sentence: S.verdict.doesNotFit(unplaced.part) };
  if (input.slicing) return { icon: "busy", sentence: S.verdict.slicing(input.plate) };
  if (noSlicer(input)) {
    return { icon: "note", sentence: S.verdict.noSlicer, primary: { label: S.verdict.openSettings, action: { do: "open-settings" } } };
  }
  const failure = sliceFailure(input);
  if (failure) {
    return { icon: "problem", sentence: failure.sentence, primary: { label: S.verdict.sliceAgain, action: { do: "slice" } } };
  }
  const sliceNow = currentSlice(input);
  if (input.slice && !sliceNow && input.slice.record.version === number) {
    return { icon: "note", sentence: S.verdict.changed, primary: { label: S.verdict.sliceAgain, action: { do: "slice" } } };
  }
  const checks = reviewChecks(proof, input.preparation?.checks);
  const advice = sliceNow?.record.job.test_piece ? null : prepareAdvice(proof);
  if (!sliceNow) {
    const plates = input.preparation?.plates.length ?? 1;
    const layout = plates > 1 ? S.verdict.fitsMany(plates, input.plate) : S.verdict.fitsOne;
    const unmet = advice?.icon === "problem";
    const reminder = advice?.icon === "note" ? S.verdict.checkInsertion : advice?.icon === "question" ? S.card.toMeasure(proof.toMeasure) : "";
    return {
      icon: unmet ? "problem" : checks.length > 0 ? "note" : advice?.icon ?? "ok",
      sentence: unmet ? advice.text : checks[0] ?? (reminder ? `${layout} ${reminder}` : layout),
      primary: { label: S.verdict.slice, action: { do: "slice" } },
    };
  }
  const plates = platesOf(input);
  if (slicedBeforePreviews(sliceNow, input.previews)) {
    // Bambu Connect cannot import it; a folder still can take it, so the review stays.
    return {
      icon: "note",
      sentence: S.verdict.previewsOutdated,
      primary: { label: S.verdict.sliceAgain, action: { do: "slice" } },
      quiet: { label: plates.count > 1 ? S.verdict.reviewPlate(plates.sliced) : S.verdict.review, action: { do: "go", stage: "print" } },
    };
  }
  const totals = sliceTotals(input);
  const rough = standInSlice(sliceNow);
  const icon = rough ? "sim" : checks.length > 0 ? "note" : advice?.icon ?? "ok";
  const piece = sliceNow.record.job.test_piece;
  if (piece) {
    // A test piece is in view: its review, and the way back to the whole part: its current
    // slice when the core holds one (shown, not sliced again), else a slice of it.
    return {
      icon,
      sentence: S.verdict.slicedTestPiece(piece.label, totals?.time ?? "", totals?.grams ?? "", rough),
      primary: { label: S.verdict.review, action: { do: "go", stage: "print" } },
      quiet: input.wholeSlice
        ? { label: S.verdict.backToWhole, action: { do: "whole-part" } }
        : { label: S.verdict.sliceWhole, action: { do: "slice" } },
    };
  }
  // The secondary slot offers a test piece of a region that rests on a guess, when the core
  // offers one (much cheaper than the whole print); ignoring it prints as always.
  const offer = sliceNow.test_piece_offer;
  return {
    icon,
    sentence:
      plates.count > 1
        ? S.verdict.slicedPlate(plates.sliced, plates.count, totals?.time ?? "", totals?.grams ?? "", rough)
        : S.verdict.sliced(totals?.time ?? "", totals?.grams ?? "", rough),
    primary: { label: plates.count > 1 ? S.verdict.reviewPlate(plates.sliced) : S.verdict.review, action: { do: "go", stage: "print" } },
    ...(offer
      ? {
          quiet: {
            label: S.verdict.testFirst(offer.piece.label, weight(offer.grams)),
            action: { do: "test-piece", name: offer.piece.name } as VerdictAction,
          },
        }
      : {}),
  };
}

/** The job the Print stage shows: one that runs, or the outcome of the newest one. */
export function shownJob(input: Pick<VerdictInput, "jobs" | "wantReview" | "slice" | "sliceStale" | "quality" | "project" | "preparation">): PrintJob | null {
  const newest = newestJob(input.jobs);
  if (!newest || newest.status === "pending") return null;
  if (ACTIVE_JOB.has(newest.status)) return newest;
  if (input.wantReview) return null;
  const slice = currentSlice(input);
  // An outcome stays while it is the outcome of the slice in view.
  return slice === null || slice.summary.sha256 === newest.slice_sha256 ? newest : null;
}

export function printVerdict(input: VerdictInput): Verdict | null {
  const busy = running(input);
  if (busy) return busy;
  const job = shownJob(input);
  if (!job && !currentSlice(input)) {
    // The same rows as Prepare: there is nothing to slice before there is a part without problems.
    const { number, proof } = current(input);
    const toDesign = { label: S.verdict.goDesign, action: { do: "go", stage: "design" } as VerdictAction };
    if (number === null) return { icon: "none", sentence: S.verdict.nothingToPrint, primary: toDesign };
    if (proof.blocking > 0) return { icon: "problem", sentence: blockingMessage(proof), primary: toDesign };
    return { icon: "none", sentence: S.verdict.sliceFirst, primary: { label: S.verdict.goPrepare, action: { do: "go", stage: "prepare" } } };
  }
  if (input.confirming) return { icon: "busy", sentence: S.verdict.waitingDialog };
  if (job) {
    const printer = input.printers?.[0]?.state;
    const again = { label: S.verdict.reviewAgain, action: { do: "review-again" } as VerdictAction };
    switch (job.status) {
      case "starting":
        return { icon: "busy", sentence: S.verdict.waitingStart(clock((input.now - job.updated_at_ms) / 1000)) };
      case "printing":
        if (job.detail.phase === "offline") return { icon: "note", sentence: S.verdict.offline };
        if (job.detail.phase === "preparing" || job.detail.phase === "heating") {
          const what = (job.detail.headline ?? "").replace(/^Getting ready:\s*/i, "").replace(/\.$/, "").toLowerCase();
          return { icon: "busy", sentence: S.verdict.gettingReady(what || "heating") };
        }
        return {
          icon: "busy",
          sentence: S.verdict.printing(printer?.layer ?? null, printer?.total_layers ?? null, job.detail.progress_percent),
        };
      case "finished": {
        // A simulated print made nothing: no green tick, and the way on is back to the part.
        if (job.detail.simulated) {
          return {
            icon: "sim",
            sentence: S.verdict.finishedSim,
            // Nothing was made: the way on is said in the inspector ("To print it for real"),
            // and going back to the part is offered without the weight of a next step.
            primary: { label: S.verdict.backDesign, action: { do: "go", stage: "design" }, calm: true },
            quiet: { label: S.verdict.runAgain, action: { do: "review-again" } },
          };
        }
        const plates = platesOf(input);
        if (plates.count > 1 && plates.sliced < plates.count) {
          return {
            icon: "ok",
            sentence: S.verdict.finishedPlate(plates.sliced, plates.count),
            primary: { label: S.verdict.goPlate(plates.sliced + 1), action: { do: "plate", plate: plates.sliced + 1 } },
            quiet: { label: S.verdict.printAgain, action: { do: "review-again" } },
          };
        }
        return { icon: "ok", sentence: S.verdict.finished, primary: { label: S.verdict.printAgain, action: { do: "review-again" } } };
      }
      case "not_started":
        return { icon: "problem", sentence: S.verdict.notStarted, primary: again };
      case "failed":
        return { icon: "problem", sentence: S.verdict.failed, primary: again };
      case "rejected":
        return { icon: "problem", sentence: S.verdict.cannotSend, primary: { label: S.verdict.backPrepare, action: { do: "go", stage: "prepare" } } };
      case "cancelled":
        return { icon: job.detail.simulated ? "sim" : "none", sentence: job.detail.simulated ? S.verdict.cancelledSim : S.verdict.cancelled, primary: again };
      case "exported":
        return { icon: "ok", sentence: S.verdict.saved };
      case "handed_off":
        return { icon: "ok", sentence: S.verdict.handedOff(handoffDetail(job).opened) };
      default:
        return { icon: "none", sentence: job.detail.message ?? job.status, primary: again };
    }
  }
  if (input.reviewError) {
    return { icon: "problem", sentence: S.verdict.cannotSend, primary: { label: S.verdict.backPrepare, action: { do: "go", stage: "prepare" } } };
  }
  if (input.reviewing || !input.review) return { icon: "busy", sentence: S.verdict.checking };
  // No button on purpose: the button that starts a print is under the numbers. The "?" is
  // for numbers that are guesses: a review of a version with a guess a requirement rests on
  // carries it; otherwise a review is a step, marked only where it is a stand-in.
  const guessed = (input.review.guesses ?? []).some((guess) => guess.requirement);
  return { icon: standInSlice(currentSlice(input)) ? "sim" : guessed ? "question" : "none", sentence: S.verdict.checkNumbers };
}

export function verdictFor(stage: Stage, input: VerdictInput): Verdict | null {
  if (stage === "design") return designVerdict(input);
  return stage === "prepare" ? prepareVerdict(input) : printVerdict(input);
}

/** The marks after the three labels of the stage switch. */
export function stageMarks(input: VerdictInput): Record<Stage, Mark> {
  const { number, proof } = current(input);
  const runBusy = input.run?.status === "running";
  let design: Mark = "none";
  if (runBusy || input.rebuild) design = "busy";
  else if (number !== null) {
    if (proof.designProblems > 0) design = "problem";
    else if (proof.toMeasure > 0) design = "measure";
    else design = proof.design === "passed" ? "done" : "attention";
  }

  let prepare: Mark = "none";
  const sliceNow = currentSlice(input);
  if (input.preparing || input.slicing) prepare = "busy";
  else if (proof.printerOnlyBlock || proof.printer === "failed") prepare = "problem";
  else if ((input.preparation?.unplaced.length ?? 0) > 0 || (input.sliceError && !noSlicer(input))) prepare = "problem";
  else if (input.slice && !sliceNow && input.slice.record.version === number) prepare = "attention";
  // A slice settles the layout, not the measurements. Keep the multi-plate
  // reminder, and never label a region test as the finished design.
  else if (sliceNow && (sliceNow.record.job.test_piece || platesOf(input).count > 1 || reviewChecks(proof, input.preparation?.checks).length > 0)) {
    prepare = "attention";
  } else if (sliceNow || (number !== null && input.preparation?.version === number)) {
    const advice = prepareAdvice(proof);
    if (advice) prepare = advice.icon === "question" ? "measure" : "attention";
    else if (sliceNow) prepare = "done";
  }

  let print: Mark = "none";
  const newest = newestJob(input.jobs);
  if (newest) {
    if (ACTIVE_JOB.has(newest.status)) print = "busy";
    // The same mark as the verdict of the review (see printVerdict).
    else if (newest.status === "pending")
      print = sliceNow && standInSlice(sliceNow) ? "sim" : (input.review?.guesses ?? []).some((guess) => guess.requirement) ? "measure" : "none";
    else if (["rejected", "not_started", "failed"].includes(newest.status)) print = "problem";
    else if (newest.status === "finished" && newest.detail.simulated) print = newest.version === number ? "sim" : "none";
    else if (["finished", "exported", "handed_off"].includes(newest.status) && newest.version === number) print = "done";
  }
  return { design, prepare, print };
}
