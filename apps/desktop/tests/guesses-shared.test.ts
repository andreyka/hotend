// The window's list of guesses is the core's: one engine result, read here and by
// `hotend_core::guesses` (crates/hotend-core/tests/fixtures/guesses.json), gives the same
// entries in the same order, the same lines, picked by the same rule, and the same bound on
// both sides.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";

import type { EngineResult, Guess, ProvenGuess, Version } from "@/lib/core";
import { sized, unitLabel } from "@/hotend/format";
import { GUESS_LINES, guessLine, guessWords, shownGuesses } from "@/hotend/inspector/PrintPanel";
import { countsText, proofOf, statusLine } from "@/hotend/proof";
import { createHotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { designVerdict, type VerdictInput } from "@/hotend/verdict";
import { markerLines } from "@/hotend/versions";

import { cableBoxClient } from "./cable-box";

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

it("keeps fractional gram units in Sizes and in the print confirmation", () => {
  expect(unitLabel("g")).toBe("g");
  expect(sized(105.25, "g")).toBe("105.25 g");
  expect(guessWords({ label: "Load", value: 105.25, unit: "g" })).toBe("Load 105.25 g");
});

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

// The Proof list leaves out the guesses a person's own report of a print proves. Every other
// place in the window that counts a version's guesses is given the same proven list, the
// store's, and counts as the Proof list does; what is a problem is not a guess and stays.
describe("every place in the window that counts a version's guesses", () => {
  // The fixture's version without its requirement that is not met, so that what it asks
  // for is the guesses.
  const settled: EngineResult = {
    ...fixture.result,
    checks: (fixture.result.checks ?? []).filter(
      (check) => !(check.id === "contract" && (check.data as { met?: unknown }).met === false),
    ),
  };
  const version = { number: 1, origin: "write_model_code", parent: null, params: {}, created_at_ms: 0, note: null } as unknown as Version;
  const proven = fixture.proven;
  const panel = proofOf(settled, proven);

  it("count what the Proof list counts once a print proves some", () => {
    expect(panel.problems).toBe(0);
    expect(proofOf(settled).toMeasure).toBeGreaterThan(panel.toMeasure);
    expect(panel.toMeasure).toBeGreaterThan(0);
    // The first marker in the conversation.
    expect(markerLines(null, { version, result: settled, proven })).toEqual([S.card.toMeasure(panel.toMeasure)]);
    // The verdict bar.
    const input = {
      project: { project: { current_version: 1 }, chat: { current_version: 1 }, versions: [version] },
      results: { 1: settled },
      proven: { 1: proven },
      look: null,
      run: null,
      rebuild: null,
      refused: null,
      rebuildError: null,
      canTalk: true,
      now: 0,
    } as unknown as VerdictInput;
    const first = panel.guesses[0];
    const said = designVerdict(input);
    expect(said?.sentence).toBe(
      first?.value ? S.verdict.firstGuess(first.label, first.value, panel.toMeasure) : S.verdict.guesses(panel.toMeasure),
    );
    expect(said?.primary).toEqual({ label: "Prepare with estimates", action: { do: "go", stage: "prepare" } });
    expect(said?.quiet).toEqual({ label: "Review estimates", action: { do: "measure" } });
  });

  it("give the project card the same count, from the proven list version_get returns", async () => {
    const store = createHotendStore(
      cableBoxClient({ version_get: vi.fn(() => Promise.resolve({ version, result: settled, proven, dir: "/data" })) }),
    );
    await store.getState().loadProjects();
    const cards = Object.values(store.getState().cards);
    expect(cards.map((card) => card.status)).toEqual([statusLine(panel)]);
    expect(cards[0]?.status?.text).toBe(S.card.toMeasure(panel.toMeasure));
  });

  it("give the Proof panel's header the verdict bar's number to measure, and a line a print proves to the notes", () => {
    // A print proves every guess of the version, as the person's reports would.
    const everyGuess = proofOf(settled).guesses.map((guess) => ({
      guess: {
        name: guess.param,
        label: guess.label,
        value: null,
        unit: "",
        note: null,
        requirement: guess.line === null ? null : (guess.line.split(":")[1] ?? null),
      },
      day: "2026-12-01",
      test_piece: null,
      delivery: "export_to_folder",
      version: 1,
    })) as unknown as ProvenGuess[];
    const asking = (lines: ReturnType<typeof proofOf>["groups"]) =>
      lines.flatMap((group) => group.lines).filter((line) => line.status === "warn" && !line.unmet);
    const none = proofOf(settled);
    for (const [name, list] of [["none", []], ["some", proven], ["every", everyGuess]] as const) {
      for (const result of [settled, fixture.result]) {
        const proof = proofOf(result, list);
        // The header says what the verdict bar says: the same number to measure, the same notes.
        expect(proof.counts.measure, name).toBe(proof.toMeasure);
        expect(proof.counts.note, name).toBe(proof.notes);
        const header = countsText(proof.counts);
        if (proof.toMeasure > 0) expect(header, name).toContain(S.card.toMeasure(proof.toMeasure));
        else expect(header, name).not.toContain("estimate");
        // Problems and what blocks Prepare do not move.
        expect([proof.problems, proof.blocking], name).toEqual([proofOf(result).problems, proofOf(result).blocking]);
      }
    }
    // Every guess proven: no line is left to measure; each that asked is a note, in Sizes' words.
    const every = proofOf(settled, everyGuess);
    expect(every.toMeasure).toBe(0);
    expect(countsText(every.counts)).not.toContain("estimate");
    const asked = asking(none.groups).filter((line) => line.icon === "question");
    expect(asked.length).toBeGreaterThan(0);
    const after = new Map(asking(every.groups).map((line) => [line.key, line]));
    for (const line of asked) {
      expect(after.get(line.key)).toMatchObject({ icon: "note", fixed: `${S.sizes.provenTitle}.`, asksMeasurement: false });
    }
    expect(every.notes).toBe(none.notes + asked.length);
    expect(designVerdict({
      project: { project: { current_version: 1 }, chat: { current_version: 1 }, versions: [version] },
      results: { 1: settled },
      proven: { 1: everyGuess },
      look: null,
      run: null,
      rebuild: null,
      refused: null,
      rebuildError: null,
      canTalk: true,
      now: 0,
    } as unknown as VerdictInput)?.sentence).toBe(S.verdict.readyNotes(every.notes));
  });

  it("leave the problem and blocking counts as they were", () => {
    const all = proofOf(fixture.result);
    const left = proofOf(fixture.result, proven);
    expect([left.problems, left.blocking]).toEqual([all.problems, all.blocking]);
    expect(left.problems).toBeGreaterThan(0);
    expect(markerLines(null, { version, result: fixture.result, proven })).toEqual([S.card.problems(all.problems)]);
  });
});
