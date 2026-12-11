// The reviewer's settings as the window reads and writes them.
import { describe, expect, it } from "vitest";

import { reviewerOf, withReviews } from "@/host/reviewer";
import type { Settings, Value } from "@/lib/core";

const settings = (review: Value) => ({ review }) as unknown as Settings;

describe("the reviewer's settings", () => {
  it("are on with three rounds and the designer's model until the person says otherwise", () => {
    const same: Value[] = [null, {}, { automatic: null, withdrawn: false }];
    for (const review of same) {
      expect(reviewerOf(settings(review))).toEqual({ provider: null, on: true, withdrawn: false, fixRounds: 3 });
    }
  });

  it("stay off for a person who turned design reviews off earlier, and say so", () => {
    expect(reviewerOf(settings({ automatic: null, withdrawn: true }))).toMatchObject({ on: false, withdrawn: true });
    expect(reviewerOf(settings({ automatic: false, withdrawn: false }))).toMatchObject({ on: false, withdrawn: false });
    expect(reviewerOf(settings({ automatic: true, withdrawn: true }))).toMatchObject({ on: true, withdrawn: false });
  });

  it("are switched without losing the rest", () => {
    const stored = { provider: { kind: "google", model: "g" }, automatic: null, fix_rounds: 0, withdrawn: true };
    expect(withReviews(settings(stored), true)).toEqual({ ...stored, automatic: true });
  });
});
