// The print verdict of a version in the Proof strip: the rows the core rendered and the wire
// carried (`verdict_rows` of version_get and of a build), shown as they came, with only the
// title and the status labels of the window's own. No verdict sentence lives in strings.ts.
import { act, cleanup, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { Proof } from "@/hotend/inspector/Proof";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import type { CoreClient, VerdictRow } from "@/lib/core";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";

afterEach(cleanup);

const ROWS: VerdictRow[] = [
  { key: "plate", kind: "problem", text: "Not planned on the Cool Plate. PLA must not be printed on the Cool Plate." },
  { key: "works", kind: "note", text: "The Textured PEI plate plans it: choose that plate in the settings." },
  { key: "refused:0", kind: "problem", text: "A slice refuses the outer wall speed limit of 100 mm/s: the installed slicer profile does not take it." },
];
const OTHER: VerdictRow[] = [
  { key: "other_settings", kind: "question", text: "This verdict was made for other settings. Build again to judge it for the current ones." },
];

/** Opens the cable box with `rows` as version 2's verdict, and draws its Proof. */
async function open(rows: VerdictRow[], answers: Partial<CoreClient> = {}): Promise<HotendStore> {
  let store: HotendStore | null = null;
  function Shown() {
    store = useHotendStore();
    const ready = useHotend((s) => s.project !== null);
    const verdict = useHotend((s) => s.verdicts[2]);
    return ready ? <Proof result={v2.result} verdict={verdict} /> : null;
  }
  const client = cableBoxClient(answers);
  const plain = client.version_get;
  client.version_get = vi.fn(async (project: string, number: number) => {
    const detail = await plain(project, number);
    return number === 2 ? { ...detail, verdict_rows: rows } : detail;
  });
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <HostProvider>
          <HotendProvider>
            <Shown />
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
  if (!store) throw new Error("the store was not created");
  return store;
}

describe("the print verdict in the Proof", () => {
  it("shows the rows version_get carries, in order, with the window's status labels", async () => {
    await open(ROWS);
    const shown = screen.getByTestId("proof-verdict");
    expect(shown.textContent).toContain(S.printVerdict.title);
    for (const row of ROWS) {
      expect(screen.getByTestId(`verdict-${row.key}`).textContent).toContain(row.text);
    }
    const order = [...shown.querySelectorAll("[data-testid^='verdict-']")].map((node) => node.getAttribute("data-testid"));
    expect(order).toEqual(ROWS.map((row) => `verdict-${row.key}`));
    expect(screen.getAllByLabelText(S.printVerdict.status.problem ?? "no label")).toHaveLength(2);
  });

  it("shows the one row the core gives for a verdict made for other settings", async () => {
    await open(OTHER);
    expect(screen.getByTestId("verdict-other_settings").textContent).toContain(OTHER[0]?.text);
    expect(screen.queryByTestId("verdict-plate")).toBeNull();
  });

  it("shows nothing for a version without a verdict", async () => {
    await open([]);
    expect(screen.queryByTestId("proof-verdict")).toBeNull();
  });

  it("takes the rows of a build from its report", async () => {
    const store = await open([], {
      parameter_set: vi.fn(() => Promise.resolve({ version: { ...v2.version, number: 3, parent: 2 }, result: v2.result, verdict_rows: ROWS })),
    });
    await act(async () => {
      store.getState().setSize("depth", 80);
      for (let turn = 0; turn < 5; turn += 1) await settled();
    });
    expect(store.getState().verdicts[3]).toEqual(ROWS);
  });
});

describe("the window's words for the verdict", () => {
  it("are the title and the status labels only", () => {
    expect(Object.keys(S.printVerdict).sort()).toEqual(["status", "title"]);
    const source = readFileSync(join(import.meta.dirname, "../src/hotend/strings.ts"), "utf8");
    for (const words of ["Planned on the", "Not planned on the", "A slice refuses", "plans it", "alone:"]) {
      expect(source).not.toContain(words);
    }
  });
});
