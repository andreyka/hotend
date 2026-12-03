// The window's list of guesses is the core's: one engine result, read here and by
// `hotend_core::guesses` (crates/hotend-core/tests/fixtures/guesses.json), gives the same
// entries in the same order, the same lines and the same bound on both sides.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import type { EngineResult, Guess } from "@/lib/core";
import { sized } from "@/hotend/format";
import { GUESS_LINES, guessLine } from "@/hotend/inspector/PrintPanel";
import { proofOf } from "@/hotend/proof";
import { S } from "@/hotend/strings";

type Fixture = { guess_lines: number; result: EngineResult; entries: Guess[]; lines: string[] };

const fixture = JSON.parse(
  readFileSync(join(import.meta.dirname, "../../../crates/hotend-core/tests/fixtures/guesses.json"), "utf8"),
) as Fixture;

describe("the guesses of the shared fixture", () => {
  it("are the core's entries, in the core's order", () => {
    const proof = proofOf(fixture.result);
    const window = proof.guesses.map((guess) => ({
      label: guess.label,
      value: guess.value,
      requirement: guess.line === null ? null : (guess.line.split(":")[1] ?? null),
    }));
    const core = fixture.entries.map((entry) => ({
      label: entry.label,
      value: entry.value === null || entry.value === undefined ? null : sized(entry.value, entry.unit ?? ""),
      requirement: entry.requirement ?? null,
    }));
    expect(window).toEqual(core);
    expect(proof.toMeasure).toBe(fixture.entries.length);
  });

  it("show the dialog's lines, with the core's bound", () => {
    expect(GUESS_LINES).toBe(fixture.guess_lines);
    const more = fixture.entries.length - GUESS_LINES;
    const lines = [...fixture.entries.slice(0, GUESS_LINES).map(guessLine), ...(more > 0 ? [S.print.guess.more(more)] : [])];
    expect(lines).toEqual(fixture.lines);
    for (const word of [/will fit/i, /\bfine\b/i, /\bok\b/i, /\bsafe\b/i, /\bdeg\b/]) {
      expect(lines.join("\n")).not.toMatch(word);
    }
  });
});
