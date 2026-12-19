// What the core shows of a version in the Proof strip (`print_rows` of version_get, of a build
// and of a slice): its print summary while a slice is current, otherwise its verdict and one
// row about the slice. The window shows the rows as they come, under the title of their kind,
// and holds no sentence of either and no rule about which to show.
import { act, cleanup, render, screen, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { Proof } from "@/hotend/inspector/Proof";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import type { CoreClient, EngineResult, PrintRows, ShellEvent, SliceOutcome, VerdictRow } from "@/lib/core";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";

afterEach(cleanup);

const ROWS: VerdictRow[] = [
  { key: "plate", kind: "problem", text: "Not planned on the Cool Plate. PLA must not be printed on the Cool Plate." },
  { key: "works", kind: "note", text: "The Textured PEI plate plans it: choose that plate in the settings." },
  { key: "refused:0", kind: "problem", text: "A slice refuses the outer wall speed limit of 100 mm/s: the installed slicer profile does not take it." },
];
const OTHER: VerdictRow = {
  key: "other_settings",
  kind: "question",
  text: "This verdict was made for other settings. Build again to judge it for the current ones.",
};
const NO_SLICE: VerdictRow = {
  key: "no_slice",
  kind: "fact",
  text: "Not sliced yet: the print time, filament and layers come from the slicer once this version is sliced.",
};
const SLICE_OTHER: VerdictRow = {
  key: "slice_other_settings",
  kind: "question",
  text: "The last slice was made for other settings. Slice again for the current ones.",
};
const SUMMARY: VerdictRow[] = [
  { key: "plate:1:what", kind: "fact", text: "Plate 1 of 1: on the Textured PEI plate, in Generic PLA." },
  { key: "plate:1:time", kind: "fact", text: "Print time 1 h 32 min, the slicer's own figure for the sliced file." },
  { key: "plate:1:filament:1", kind: "fact", text: "Filament from slot 1: 3.42 m, 10.31 g, as the sliced file states." },
  { key: "plate:1:proof", kind: "fact", text: "The proof passed: the sliced file states every print setting Hotend asked for." },
];

const verdict = (rows: VerdictRow[]): PrintRows => ({ kind: "verdict", rows });
const summary = (rows: VerdictRow[]): PrintRows => ({ kind: "summary", rows });

/** Opens the cable box with version 2's `print_rows` as `rows()` gives them at each
 *  version_get, and draws its Proof. */
async function open(rows: () => PrintRows | null, answers: Partial<CoreClient> = {}, result: EngineResult = v2.result): Promise<HotendStore> {
  let store: HotendStore | null = null;
  function Shown() {
    store = useHotendStore();
    const ready = useHotend((s) => s.project !== null);
    const shown = useHotend((s) => s.printRows[2]);
    return ready ? <Proof result={result} rows={shown} /> : null;
  }
  const client = cableBoxClient(answers);
  const plain = client.version_get;
  client.version_get = vi.fn(async (project: string, number: number) => {
    const detail = await plain(project, number);
    if (number !== 2) return detail;
    // The verdict's own rows ride along; the window must not read them.
    return { ...detail, verdict_rows: [OTHER], print_rows: rows() };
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

function shownKeys(): (string | null)[] {
  const shown = screen.getByTestId("proof-verdict");
  return [...shown.querySelectorAll("[data-testid^='verdict-']")].map((node) => node.getAttribute("data-testid"));
}

describe("the print verdict in the Proof", () => {
  it("labels both outcomes in words and offers CAD review with printing blocked", async () => {
    const result: EngineResult = {
      ...v2.result, status: "check_error", param_specs: {}, questions: [],
      checks: v2.result.checks?.filter((row) => row.status !== "warn")
        .map((row) => row.id === "fits_build_volume" ? { ...row, status: "fail" } : row),
    };
    await open(() => null, {}, result);
    const design = within(screen.getByTestId("proof-design"));
    const printer = within(screen.getByTestId("proof-printer"));
    expect(design.getByRole("term").textContent).toBe("CAD checks");
    expect(design.getByRole("definition").textContent).toBe("Passed");
    expect(printer.getByRole("term").textContent).toBe("Printer checks");
    expect(printer.getByRole("definition").textContent).toBe("Failed");
    expect(screen.getByText(S.proof.reviewModel)).toBeTruthy();
    expect(screen.getByTestId("proof-group-prints").textContent).toContain(S.proof.fits.other);
    expect(screen.getByTestId("proof-group-geometry").textContent).toContain(S.proof.groups.geometry);
  });

  it("shows the verdict's rows as they come, with the window's status labels", async () => {
    await open(() => verdict([...ROWS, NO_SLICE]));
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.title);
    for (const row of [...ROWS, NO_SLICE]) {
      expect(screen.getByTestId(`verdict-${row.key}`).textContent).toContain(row.text);
    }
    expect(shownKeys()).toEqual([...ROWS, NO_SLICE].map((row) => `verdict-${row.key}`));
    expect(screen.getAllByLabelText(S.printVerdict.status.problem ?? "no label")).toHaveLength(2);
  });

  it("marks each kind with its own icon and label: a fact is neutral, never the green tick", async () => {
    const FACT: VerdictRow = { key: "plate", kind: "fact", text: "Planned on the Textured PEI plate: supports off, adhesion level 1." };
    const NOTE: VerdictRow = { key: "works", kind: "note", text: "The Textured PEI plate plans it: choose that plate in the settings." };
    const PROBLEM: VerdictRow = { key: "refused:0", kind: "problem", text: "A slice refuses the outer wall speed limit of 100 mm/s." };
    await open(() => verdict([FACT, NOTE, PROBLEM, OTHER]));
    const want: [VerdictRow, string, string, string][] = [
      [FACT, "Fact", "lucide-info", "text-app-text-2"],
      [NOTE, "Note", "lucide-triangle-alert", "text-app-warn"],
      [PROBLEM, "Problem", "lucide-circle-x", "text-app-fail"],
      [OTHER, "Not checked", "lucide-circle-question-mark", "text-app-warn"],
    ];
    for (const [row, label, icon, tone] of want) {
      const mark = screen.getByTestId(`verdict-${row.key}`).querySelector("svg");
      expect(mark?.getAttribute("data-status")).toBe(row.kind);
      expect(mark?.getAttribute("aria-label")).toBe(label);
      expect(S.printVerdict.status[row.kind]).toBe(label);
      expect(mark?.getAttribute("class")).toContain(icon);
      expect(mark?.getAttribute("class")).toContain(tone);
      expect(mark?.getAttribute("class")).not.toContain("text-app-ok");
    }
    expect(screen.getAllByLabelText("Fact")).toHaveLength(1);
  });

  it("shows a verdict and a slice made for other settings as the two rows the core gives", async () => {
    await open(() => verdict([OTHER, SLICE_OTHER]));
    expect(shownKeys()).toEqual(["verdict-other_settings", "verdict-slice_other_settings"]);
    expect(screen.getByTestId("verdict-slice_other_settings").textContent).toContain(SLICE_OTHER.text);
  });

  it("rechecks the precise saved version without editing a slider and leaves it intact on refusal", async () => {
    const version_rebuild = vi.fn().mockResolvedValue({ version: null, result: { error: { message: "Recheck failed" } } });
    const parameter_set = vi.fn();
    const store = await open(() => verdict([OTHER]), { version_rebuild, parameter_set });
    await act(async () => {
      screen.getByTestId("recheck-settings").click();
      await settled();
    });
    expect(version_rebuild).toHaveBeenCalledExactlyOnceWith(PROJECT, PROJECT, 2);
    expect(parameter_set).not.toHaveBeenCalled();
    expect(store.getState().rebuild).toBeNull();
    expect(store.getState().error?.message).toBe("Recheck failed");
    expect(store.getState().project?.chat.current_version).toBe(2);
  });

  it("shows nothing for a version without rows", async () => {
    await open(() => null);
    expect(screen.queryByTestId("proof-verdict")).toBeNull();
  });

  it("takes the rows of a build from its report", async () => {
    const store = await open(() => null, {
      parameter_set: vi.fn(() =>
        Promise.resolve({
          version: { ...v2.version, number: 3, parent: 2 },
          result: v2.result,
          verdict_rows: ROWS,
          print_rows: verdict([...ROWS, NO_SLICE]),
        }),
      ),
    });
    await act(async () => {
      store.getState().setSize("depth", 80);
      for (let turn = 0; turn < 5; turn += 1) await settled();
    });
    expect(store.getState().printRows[3]).toEqual(verdict([...ROWS, NO_SLICE]));
  });
});

describe("the print summary in the Proof", () => {
  it("shows the summary's rows under its own title when the core gives them", async () => {
    await open(() => summary(SUMMARY));
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.summaryTitle);
    expect(shownKeys()).toEqual(SUMMARY.map((row) => `verdict-${row.key}`));
    expect(screen.queryByTestId("verdict-other_settings")).toBeNull();
  });

  it("reads the rows again after a slice: the summary the core now gives replaces the verdict", async () => {
    let sliced = false;
    const store = await open(() => (sliced ? summary(SUMMARY) : verdict([...ROWS, NO_SLICE])), {
      slice_run: vi.fn(() => {
        sliced = true;
        return Promise.resolve({
          record: { project_id: PROJECT, version: 2, profile_hash: "h", profile: "demo-0.20mm", summary: null, job: { plate: 1 }, created_at_ms: 1 },
          summary: { status: "ok", output: "a.gcode.3mf", sha256: "s", time_s: 5522, filament: [], layers: 64, warnings: [], slicer: { name: "x", version: "1" } },
          preparation: null,
          output_path: "/data/a.gcode.3mf",
          summary_rows: SUMMARY,
          print_rows: summary(SUMMARY),
        } as unknown as SliceOutcome);
      }),
    });
    expect(screen.getByTestId("verdict-no_slice")).toBeTruthy();
    await act(async () => {
      await store.getState().sliceNow();
      await settled();
    });
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.summaryTitle);
    expect(shownKeys()).toEqual(SUMMARY.map((row) => `verdict-${row.key}`));
  });
});

describe("the strip after the assistant acts", () => {
  /** One event of an assistant run on the cable box. */
  const agent = (event: Record<string, unknown>): ShellEvent =>
    ({ channel: "run", run_id: "r1", project_id: PROJECT, event: { kind: "agent", event } }) as unknown as ShellEvent;

  it("reads the rows again after the assistant slices, so an old summary never stays", async () => {
    let sliced = false;
    const store = await open(() => (sliced ? summary(SUMMARY) : verdict([...ROWS, NO_SLICE])));
    expect(shownKeys()).toContain("verdict-no_slice");
    // The assistant's slice: the core now has a current slice of the version.
    await act(async () => {
      store.getState().receive(agent({ type: "tool_start", name: "slice", tool_call_id: "c1" }));
      sliced = true;
      store.getState().receive(agent({ type: "tool_end", name: "slice", tool_call_id: "c1", ok: true, summary: "status: ok", images: 0 }));
      for (let turn = 0; turn < 8; turn += 1) await settled();
    });
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.summaryTitle);
    expect(shownKeys()).toEqual(SUMMARY.map((row) => `verdict-${row.key}`));
  });

  it("reads the rows again when the assistant's run ends, after it laid the version out again", async () => {
    let laidOut = false;
    const store = await open(() => (laidOut ? verdict([...ROWS, NO_SLICE]) : summary(SUMMARY)));
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.summaryTitle);
    // The run lays the version out again (its slice is of the old layout) and ends.
    await act(async () => {
      store.getState().receive(agent({ type: "tool_start", name: "print_plan", tool_call_id: "c1" }));
      laidOut = true;
      store.getState().receive(agent({ type: "tool_end", name: "print_plan", tool_call_id: "c1", ok: true, summary: "ok", images: 0 }));
      store
        .getState()
        .receive({ channel: "run", run_id: "r1", project_id: PROJECT, event: { kind: "finished", stop_reason: "end_turn", error: null } } as unknown as ShellEvent);
      for (let turn = 0; turn < 8; turn += 1) await settled();
    });
    expect(screen.getByTestId("proof-verdict-title").textContent).toBe(S.printVerdict.title);
    expect(shownKeys()).toEqual([...ROWS, NO_SLICE].map((row) => `verdict-${row.key}`));
  });
});

describe("the window's words for the verdict and the summary", () => {
  it("are the titles and the status labels only", () => {
    expect(Object.keys(S.printVerdict).sort()).toEqual(["status", "summaryTitle", "title"]);
    const source = readFileSync(join(import.meta.dirname, "../src/hotend/strings.ts"), "utf8");
    for (const words of [
      "Planned on the",
      "Not planned on the",
      "A slice refuses",
      "plans it",
      "alone:",
      "come from the slicer once this version is sliced",
      "made for other settings",
      "Print time",
      "as the sliced file states",
      "The proof passed",
      "has no slice for the current layout",
    ]) {
      expect(source).not.toContain(words);
    }
  });
});
