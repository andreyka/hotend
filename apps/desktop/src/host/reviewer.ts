// The design reviewer's settings, as the core keeps them (hotend_core::settings::ReviewSettings).
// The wire carries them as plain JSON, so they are read here with care and written back whole.
import type { ProviderSettings, Settings, Value } from "@/lib/core";

export interface Reviewer {
  /** The reviewer's own provider and model; null follows a compatible designer. */
  provider: ProviderSettings | null;
  on: boolean;
  /** Restrict review to flagged designs. This preference alone never enables review. */
  selective: boolean;
  /** Off because the person turned design reviews off before this setting existed. */
  withdrawn: boolean;
  fixRounds: number;
  /** What the core says of the reviewer as it is set up: the cost, the daily limits. */
  about: string[];
}

/** The most rounds (`hotend_core::settings::MAX_FIX_ROUNDS`). */
export const MAX_ROUNDS = 5;

function fields(settings: Settings): { [key: string]: Value } {
  const review = settings.review ?? null;
  return review !== null && typeof review === "object" && !Array.isArray(review) ? (review as { [key: string]: Value }) : {};
}

export function reviewerOf(settings: Settings): Reviewer {
  const review = fields(settings);
  const said = typeof review.automatic === "boolean" ? review.automatic : null;
  const withdrawn = said === null && review.withdrawn === true;
  return {
    provider: (review.provider ?? null) as unknown as ProviderSettings | null,
    on: said === true,
    selective: review.selective === true,
    withdrawn,
    fixRounds: typeof review.fix_rounds === "number" ? review.fix_rounds : 3,
    about: Array.isArray(review.about) ? review.about.filter((line) => typeof line === "string") : [],
  };
}

/** A local designer alone never opts into image review. An incomplete explicit
 * choice also stays inactive, even if a cloud designer is available. */
export function reviewReceiver(reviewer: Reviewer, designer: ProviderSettings | null): ProviderSettings | null {
  if (!reviewer.on) return null;
  const receiver = reviewer.provider ?? (designer?.kind === "ollama" ? null : designer);
  return typeof receiver?.model === "string" && receiver.model.trim() ? receiver : null;
}

/** Drop the previous model's computed prices and limits until the core refreshes them. */
export function withReviewer(settings: Settings, provider: ProviderSettings | null): Value {
  const review = { ...fields(settings) };
  delete review.about;
  return { ...review, provider: provider === null ? null : { kind: provider.kind, model: provider.model } };
}

/** The stored reviewer settings with another number of rounds. */
export function withRounds(settings: Settings, rounds: number): Value {
  return { ...fields(settings), fix_rounds: Math.min(MAX_ROUNDS, Math.max(0, Math.round(rounds))) };
}

/** Remember the scope without changing the maker's decision to opt in. */
export function withReviewScope(settings: Settings, selective: boolean): Value {
  return { ...fields(settings), selective };
}

/** The stored reviewer settings with reviews turned on or off. */
export function withReviews(settings: Settings, on: boolean): Value {
  return { ...fields(settings), automatic: on };
}
