// The window's list of guesses is the core's: one engine result, read here and by
// `hotend_core::guesses` (crates/hotend-core/tests/fixtures/guesses.json), gives the same
// entries in the same order, the same lines, picked by the same rule, and the same bound on
// both sides.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import type { EngineResult, Guess, ProvenGuess } from "@/lib/core";
import { sized } from "@/hotend/format";
import { GUESS_LINES, guessLine, shownGuesses } from "@/hotend/inspector/PrintPanel";
import { proofOf } from "@/hotend/proof";
import { S } from "@/hotend/strings";

type Picks = { kinds: string; picked: number[]; more: number };
type Fixture = {
  guess_lines: number;
  result: EngineResult;
  entries: Guess[];
  lines: string[];
  picks: Picks[];
  proven: ProvenGuess[];
  proven_left: number[];
};

const fixture = JSON.parse(
  readFileSync(join(import.meta.dirname, "../../../crates/hotend-core/tests/fixtures/guesses.json"), "utf8"),
) as Fixture;

describe("the guesses of the shared fixture", () => {
  it("are the core's entries, in the core's order, each size by its name", () => {
    const proof = proofOf(fixture.result);
    const window = proof.guesses.map((guess) => ({
      name: guess.param,
      label: guess.label,
      value: guess.value,
      requirement: guess.line === null ? null : (guess.line.split(":")[1] ?? null),
    }));
    const core = fixture.entries.map((entry) => ({
      name: entry.name ?? null,
      label: entry.label,
      value: entry.value === null || entry.value === undefined ? null : sized(entry.value, entry.unit ?? ""),
      requirement: entry.requirement ?? null,
    }));
    expect(window).toEqual(core);
    expect(proof.toMeasure).toBe(fixture.entries.length);
  });

  it("leave out the guesses a report of a print proves, by the core's key", () => {
    const left = proofOf(fixture.result, fixture.proven).guesses.map((guess) => guess.label);
    expect(left).toEqual(fixture.proven_left.map((at) => fixture.entries[at]?.label));
    expect(proofOf(fixture.result, fixture.proven).toMeasure).toBe(fixture.proven_left.length);
    // Without proofs nothing is left out.
    expect(proofOf(fixture.result, []).guesses).toHaveLength(fixture.entries.length);
  });

  it("show the dialog's lines, picked by the core's rule, with the core's bound", () => {
    expect(GUESS_LINES).toBe(fixture.guess_lines);
    const { shown, more } = shownGuesses(fixture.entries);
    const lines = [...shown.map(guessLine), ...(more > 0 ? [S.print.guess.more(more)] : [])];
    expect(lines).toEqual(fixture.lines);
    for (const word of [/will fit/i, /\bfine\b/i, /\bok\b/i, /\bsafe\b/i, /\bdeg\b/]) {
      expect(lines.join("\n")).not.toMatch(word);
    }
    // Both kinds side by side: a question with no size behind it first, then a size.
    expect(shown.map((guess) => guess.value === null || guess.value === undefined)).toEqual([true, false, true, false, true, false]);
  });
});

describe("which guesses of a long list get a line", () => {
  // Entry i from letter i, as the core's test builds it: a = no size behind it, s = a guessed
  // size a requirement rests on, u = a guessed size no requirement lists.
  const lettered = (kinds: string): Guess[] =>
    [...kinds].map((kind, index) => ({
      label: String(index),
      value: kind === "a" ? null : 1,
      unit: kind === "a" ? "" : "mm",
      note: null,
      requirement: kind === "u" ? null : `r${String(index)}`,
    }));

  it("are the core's picks: turns between the two queues, the unlisted sizes last", () => {
    expect(fixture.picks.length).toBeGreaterThanOrEqual(6);
    for (const pick of fixture.picks) {
      const all = lettered(pick.kinds);
      const { shown, more } = shownGuesses(all);
      expect(
        shown.map((guess) => Number(guess.label)),
        pick.kinds,
      ).toEqual(pick.picked);
      expect(more, pick.kinds).toBe(pick.more);
    }
  });
});
