// The builder and reviewer cycle as the window shows it: the core runs it and says each step
// (the `review_cycle` events); what it found and changed is in the stored conversation.
import type { CycleStep, TranscriptEntry } from "@/lib/core";

import { S } from "./strings";

/** A cycle in progress. */
export type CycleState = {
  /** `run_cancel` with it stops the cycle. */
  id: string;
  chatId: string;
  step: CycleStep | null;
  /** Stop was pressed and its end has not come yet. */
  stopping: boolean;
};

/** The transcript roles of the cycle (`hotend_core::review_cycle`). */
export const REVIEWER = "reviewer";
export const NOTE = "review_note";

/** Whether a stored line starts a run: the maker's message or the reviewer's. */
export function isMessage(entry: Pick<TranscriptEntry, "role">): boolean {
  return entry.role === "user" || entry.role === REVIEWER;
}

/** Whether a stored line is Hotend's answer, and not a message or a note about a cycle. */
export function isAnswer(entry: Pick<TranscriptEntry, "role">): boolean {
  return !isMessage(entry) && entry.role !== NOTE;
}

/** The one line that says where a cycle is. */
export function cycleLine(cycle: CycleState): string {
  const step = cycle.step;
  if (cycle.stopping) return S.review.stopping;
  if (step === null || step.step === "preparing") return S.review.preparing;
  if (step.step === "fixing") return S.review.fixing(step.doubts);
  if (step.step !== "reviewing") return S.review.stopping;
  if (step.rounds === 0) return S.review.looking(step.version);
  return step.round > step.rounds ? S.review.lastLook(step.version) : S.review.lookingRound(step.version, step.round, step.rounds);
}

/** The doubts of a message to the designer: its numbered lines, without Hotend's own text. */
export function doubtLines(text: string): string[] {
  return text.split("\n").flatMap((line) => {
    const found = /^\d+\. (.+)$/.exec(line);
    return found?.[1] === undefined ? [] : [found[1]];
  });
}
