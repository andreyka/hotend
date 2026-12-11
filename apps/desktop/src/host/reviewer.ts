// The design reviewer's settings, as the core keeps them (hotend_core::settings::ReviewSettings).
// The wire carries them as plain JSON, so they are read here with care and written back whole.
import type { ProviderSettings, Settings, Value } from "@/lib/core";

export interface Reviewer {
  /** The reviewer's own provider and model; null for the designer's. */
  provider: ProviderSettings | null;
  on: boolean;
  /** Off because the person turned design reviews off before this setting existed. */
  withdrawn: boolean;
  fixRounds: number;
}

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
    on: said ?? !withdrawn,
    withdrawn,
    fixRounds: typeof review.fix_rounds === "number" ? review.fix_rounds : 3,
  };
}

/** The stored reviewer settings with reviews turned on or off. */
export function withReviews(settings: Settings, on: boolean): Value {
  return { ...fields(settings), automatic: on };
}
