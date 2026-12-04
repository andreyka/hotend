// The verdict bar and the conversation's markers of an open project read the store's proven
// guesses, as the Proof list does: one engine result, the shared guesses fixture's, served for
// every version with the proven list version_get returns for that version.
import { act, cleanup, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotendStore, useVerdictInput } from "@/hotend/context";
import { proofOf } from "@/hotend/proof";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { designVerdict } from "@/hotend/verdict";
import type { EngineResult, ProvenGuess } from "@/lib/core";

import { cableBoxClient, PROJECT, settled } from "./cable-box";

afterEach(cleanup);

const fixture = JSON.parse(
  readFileSync(join(import.meta.dirname, "../../../crates/hotend-core/tests/fixtures/guesses.json"), "utf8"),
) as { result: EngineResult; proven: ProvenGuess[] };

// Without its requirement that is not met, so that what the version asks for is the guesses.
const result: EngineResult = {
  ...fixture.result,
  checks: (fixture.result.checks ?? []).filter(
    (check) => !(check.id === "contract" && (check.data as { met?: unknown }).met === false),
  ),
};

// Version 1: a print proves every guess. Version 2, the current one: the fixture's proven list.
const everyGuess: ProvenGuess[] = proofOf(result).guesses.map((guess) => ({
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
const provenOf: Record<number, ProvenGuess[]> = { 1: everyGuess, 2: fixture.proven };

async function open(): Promise<void> {
  let store: HotendStore | null = null;
  function Said() {
    store = useHotendStore();
    const input = useVerdictInput();
    return <p data-testid="said">{designVerdict(input)?.sentence ?? ""}</p>;
  }
  const client = cableBoxClient();
  const plain = client.version_get;
  client.version_get = vi.fn(async (project: string, number: number) => {
    const detail = await plain(project, number);
    return { ...detail, result, proven: provenOf[number] ?? [] };
  });
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <HostProvider>
          <HotendProvider>
            <Said />
            <Conversation projectId={PROJECT} />
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await (store as HotendStore | null)?.getState().openProject(PROJECT);
    await settled();
  });
}

describe("an open project whose guesses a print proves", () => {
  it("counts them in the verdict bar and the first marker as the Proof list does", async () => {
    await open();
    // The verdict bar, for the current version.
    const now = proofOf(result, provenOf[2]);
    expect(now.toMeasure).toBeGreaterThan(0);
    expect(now.toMeasure).toBeLessThan(proofOf(result).toMeasure);
    const first = now.guesses[0];
    expect(screen.getByTestId("said").textContent).toBe(
      first?.value ? S.verdict.firstGuess(first.label, first.value, now.toMeasure) : S.verdict.guesses(now.toMeasure),
    );
    // The first marker, for version 1: nothing left to measure, its line and icon say so.
    const one = proofOf(result, provenOf[1]);
    expect(one.toMeasure).toBe(0);
    expect(one.notes).toBeGreaterThan(0);
    const marker = screen.getByTestId("marker-1");
    expect(marker.textContent).toContain(S.card.notes(one.notes));
    expect(marker.textContent).not.toContain(S.card.toMeasure(proofOf(result).toMeasure));
    expect(marker.querySelector("[data-status]")?.getAttribute("data-status")).toBe("note");
  });
});
