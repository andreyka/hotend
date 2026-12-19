// The reviewer's settings as the window reads and writes them.
import { describe, expect, it } from "vitest";

import { reviewerOf, reviewReceiver, withReviewer, withReviews, withReviewScope, withRounds } from "@/host/reviewer";
import type { Settings, Value } from "@/lib/core";

const settings = (review: Value) => ({ review }) as unknown as Settings;

describe("the reviewer's settings", () => {
  it("default to off while retaining three fix rounds for opt-in", () => {
    const same: Value[] = [null, {}, { automatic: null, withdrawn: false }, { automatic: "true" }];
    for (const review of same) {
      expect(reviewerOf(settings(review))).toEqual({ provider: null, on: false, selective: false, withdrawn: false, fixRounds: 3, about: [] });
    }
  });

  it("keep selective scope separate from permission and the repair limit", () => {
    const prior = settings({ automatic: false, fix_rounds: 0 });
    const scope = withReviewScope(prior, true);
    expect(scope).toEqual({ automatic: false, selective: true, fix_rounds: 0 });
    expect(reviewReceiver(reviewerOf(settings(scope)), { kind: "google", model: "g" })).toBeNull();
    expect(withReviews(settings(scope), true)).toEqual({ automatic: true, selective: true, fix_rounds: 0 });
    expect(reviewerOf(settings({ automatic: true, selective: "true" })).selective).toBe(false);
  });

  it("stay off for a person who turned design reviews off earlier, and say so", () => {
    expect(reviewerOf(settings({ automatic: null, withdrawn: true }))).toMatchObject({ on: false, withdrawn: true });
    expect(reviewerOf(settings({ automatic: false, withdrawn: false }))).toMatchObject({ on: false, withdrawn: false });
    expect(reviewerOf(settings({ automatic: true, withdrawn: true }))).toMatchObject({ on: true, withdrawn: false });
  });

  it("never substitutes a cloud reviewer for a local or incomplete choice", () => {
    const local = { kind: "ollama", model: "local-vision" } as const;
    const cloud = { kind: "google", model: "cloud" } as const;
    expect(reviewReceiver(reviewerOf(settings({})), cloud)).toBeNull();
    expect(reviewReceiver(reviewerOf(settings({ provider: local })), cloud)).toBeNull();
    expect(reviewReceiver(reviewerOf(settings({ automatic: true })), cloud)).toEqual(cloud);
    expect(reviewReceiver(reviewerOf(settings({ automatic: true })), local)).toBeNull();
    expect(reviewReceiver(reviewerOf(settings({ automatic: true, provider: local })), cloud)).toEqual(local);
    expect(reviewReceiver(reviewerOf(settings({ provider: local, automatic: false })), cloud)).toBeNull();
    expect(reviewReceiver(reviewerOf(settings({ automatic: true, provider: { kind: "ollama", model: "   " } })), cloud)).toBeNull();
    expect(reviewReceiver(reviewerOf(settings({ automatic: true, provider: { kind: "ollama" } })), cloud)).toBeNull();
  });

  it("are switched without losing the rest", () => {
    const stored = { provider: { kind: "google", model: "g" }, automatic: null, fix_rounds: 0, withdrawn: true };
    expect(withReviews(settings(stored), true)).toEqual({ ...stored, automatic: true });
  });

  it("take another reviewer and between no and five rounds, and only sentences to show", () => {
    const stored = settings({ provider: null, automatic: null, fix_rounds: 3, about: ["One review costs a little.", 4, null] });
    expect(reviewerOf(stored).about).toEqual(["One review costs a little."]);
    expect(withReviewer(stored, { kind: "google", model: "g" })).toMatchObject({ provider: { kind: "google", model: "g" }, fix_rounds: 3 });
    expect(withReviewer(settings({ provider: { kind: "google", model: "g" } }), null)).toEqual({ provider: null });
    expect([-1, 0, 2, 9].map((rounds) => (withRounds(stored, rounds) as { fix_rounds: number }).fix_rounds)).toEqual([0, 0, 2, 5]);
  });
});
