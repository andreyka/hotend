// A linked printer is shown as itself (part C): the chip and the Settings card carry its
// own live state with no Simulated tag, the plate caption names the X2D, Bambu Connect is
// preselected, and the simulated print is named a practice run. Without a link everything
// stays as it was. What the printer says is shown as one clipped line, quoted.
import { act, cleanup, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { Printer as SettingsPrinter } from "@/host/Settings";
import { H } from "@/host/strings";
import type { CoreClient, LanPrinterStatus, PrintReview, SliceOutcome } from "@/lib/core";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { PrintPanel } from "@/hotend/inspector/PrintPanel";
import { liveState, type PrinterLanView } from "@/hotend/printerLan";
import type { HotendState, HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { PrinterChip } from "@/hotend/TitleBar";

import { cableBoxClient, PROJECT, settled } from "./cable-box";

afterEach(cleanup);

async function open(answers: Partial<CoreClient>, children: React.ReactNode, state: Partial<HotendState> = {}): Promise<HotendStore> {
  let store: HotendStore | null = null;
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      store = found;
    }, [found]);
    const ready = useHotend((s) => s.project !== null);
    return ready ? children : null;
  }
  render(
    <MemoryRouter>
      <CoreContext value={cableBoxClient(answers)}>
        <HostProvider>
          <HotendProvider>
            <Grab />
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await (store as HotendStore | null)?.getState().openProject(PROJECT);
    await settled();
    (store as HotendStore | null)?.setState(state);
    await settled();
  });
  if (!store) throw new Error("the store was not created");
  return store;
}

const deliveries = ["simulated_printer", "bambu_connect", "export_to_folder"].map((kind) => ({
  kind,
  name: kind,
  enabled: true,
  disabled_reason: null,
  sends_file: false,
  starts_print: false,
  controls_print: false,
  live_status: false,
  reports_result: false,
  can: [],
  cannot: [],
  cost: "",
  needs: [],
}));

const printer = {
  id: "simulated-x2d",
  name: "Simulated X2D",
  model: "X2D",
  serial: "S",
  simulated: true,
  state: { phase: "idle", headline: "", progress_percent: null, remaining_minutes: null, layer: null, total_layers: null, job_name: null, bed_c: null, problems: [], ams: [] },
  deliveries,
} as unknown as NonNullable<HotendState["printers"]>[number];

const status = (phase: string, problems: { message: string; meaning: string | null }[] = []): LanPrinterStatus =>
  ({
    state: { phase, headline: "", progress_percent: phase === "printing" ? 42 : null, remaining_minutes: phase === "printing" ? 30 : null, problems },
    nozzles: [],
    bed: {},
    chamber: {},
    reports: 1,
    job_id: null,
    matched_name: null,
    matched_by: null,
    connected: true,
    received_at_ms: null,
    spools: [],
    left_out: [],
  }) as unknown as LanPrinterStatus;

// A sliced plate under review, so that Send to is shown.
const sliced = {
  slice: {
    record: {
      project_id: PROJECT,
      version: 2,
      profile_hash: "h",
      profile: "demo-0.20mm",
      summary: null,
      job: { plate: 1, printer_id: "bambu-x2d", material: { id: "pla-basic", family: "PLA" }, pieces: ["box"], prepared_at_ms: 1 },
      created_at_ms: 9e15,
    },
    summary: { status: "ok", output: "plate.gcode.3mf", sha256: "sha-of-the-slice", time_s: 3600, filament: [], layers: 200, warnings: [], slicer: { name: "Bambu Studio", version: "2.3.0" } },
    preparation: null,
    output_path: "/data/plate.gcode.3mf",
  } as unknown as SliceOutcome,
  preparation: { version: 2, created_at_ms: 1, plates: [{ index: 1, size: [256, 256], items: [] }], unplaced: [] } as unknown as HotendState["preparation"],
  review: {
    job: { id: "job-1", project_id: PROJECT, version: 2, slice_sha256: "sha-of-the-slice", note: "", status: "pending", delivery: null, created_at_ms: 1, updated_at_ms: 2, detail: { simulated: false, problems: [], findings: [] } },
    delivery: { kind: "simulated_printer" },
    simulated: true,
    printer: null,
    plate: 1,
    pieces: [],
    summary: { file_name: "f", sha256: "sha-of-the-slice", size_bytes: 1, plate: 1, estimated_seconds: 60, layers: 2, filaments: [], max_nozzle_c: 200, max_bed_c: 60, max_chamber_c: null, extent: null },
    review_text: "t",
    warnings: [],
    spools: [],
    web_numbers: [],
  } as unknown as PrintReview,
};

const lan = (change: Partial<PrinterLanView> = {}): PrinterLanView => ({ linked: true, link: null, latest: null, ...change });

describe("the live state of a linked printer", () => {
  it("says how the connection goes, then what the printer reports, its words quoted and clipped", () => {
    expect(liveState(lan()).line).toBe(S.chip.connecting);
    expect(liveState(lan({ link: { state: "not_connected", reason: "the printer cannot be reached", retry_in_s: 20 } })).line).toBe(
      "Not connected: the printer cannot be reached",
    );
    expect(liveState(lan({ link: { state: "stopped", reason: null, retry_in_s: null } })).line).toBe("Not connected.");
    expect(liveState(lan({ latest: status("printing") }))).toMatchObject({ percent: 42, line: S.chip.line(42, 30) });
    expect(liveState(lan({ latest: status("finished") })).line).toBe(S.chip.finished);
    const long = `Nozzle\n${"x".repeat(400)}`;
    const said = liveState(lan({ latest: status("failed", [{ message: long, meaning: null }]) }));
    // The connection is fine: it is the printer's last print that did not finish.
    expect(said.line).toBe("Connected. The printer says its last print did not finish.");
    expect(said.problems).toHaveLength(1);
    const problem = said.problems[0] ?? "";
    expect(problem.startsWith("The printer reports: “Nozzle x")).toBe(true);
    expect(problem).not.toContain("\n");
    expect(problem.length).toBeLessThan(200);
  });

  it("names the plate after the X2D itself, while the print stage keeps the simulated print's words", () => {
    expect(S.stage.plateLinked("Bambu Lab X2D", 256, 256)).toBe("Bambu Lab X2D · plate 256 × 256 mm");
    expect(S.stage.plateShortLinked(256, 256)).toBe("Plate 256 × 256 mm · X2D");
    expect(S.stage.plateShort(256, 256)).toContain("Simulated");
  });
});

describe("the printer chip", () => {
  it("shows a linked printer with its own state and no Simulated tag", async () => {
    await open({}, <PrinterChip />, {
      printers: [printer],
      printerLan: lan({ latest: status("idle", [{ message: "HMS 0300", meaning: "The heatbed temperature is abnormal" }]) }),
    });
    const chip = screen.getByTestId("printer-chip");
    expect(chip.textContent).toBe(S.chip.name);
    expect(chip.getAttribute("aria-label")).not.toContain(S.printerTag);
    expect(chip.getAttribute("aria-label")).toContain(S.chip.idle);
    await act(async () => {
      chip.click();
      await settled();
    });
    const real = screen.getByTestId("chip-real").textContent;
    expect(real).toContain("The printer reports: “The heatbed temperature is abnormal”");
    expect(real).toContain(S.chip.fromPrinter);
    expect(screen.queryByText(S.chip.nothing)).toBeNull();
  });

  it("stays the simulated printer when no printer is linked", async () => {
    await open({}, <PrinterChip />, { printers: [printer], printerLan: lan({ linked: false }) });
    const chip = screen.getByTestId("printer-chip");
    expect(chip.textContent).toContain(S.printerTag);
    expect(chip.getAttribute("aria-label")).toContain(S.printerTag);
    expect(screen.queryByTestId("chip-real")).toBeNull();
  });
});

describe("Send to with a linked printer", () => {
  it("names the simulated print a practice run, and keeps its own words without a link", async () => {
    for (const [linked, name, under] of [
      [true, S.print.simulated.practiceName, S.print.simulated.practiceUnder],
      [false, S.print.simulated.name, S.print.simulated.under],
    ] as const) {
      await open({ print_jobs: vi.fn(() => Promise.resolve([])) }, <PrintPanel />, { ...sliced, printers: [printer], printerLan: lan({ linked }) });
      expect(screen.getByTestId("simulated-under").textContent).toBe(under);
      expect(screen.getByTestId("send-to").textContent).toContain(name);
      cleanup();
    }
  });

  it("preselects Bambu Connect when the printer is linked, until the person chooses", async () => {
    const setup = (linked: boolean) =>
      vi.fn(() =>
        Promise.resolve({
          address: null,
          trust: "unconfirmed",
          access_code: "missing",
          access_code_store: "environment",
          watching: false,
          access_code_present: linked,
          linked,
          link: null,
        }),
      ) as unknown as CoreClient["printer_lan_get"];
    const linked = await open({ printer_lan_get: setup(true) }, null);
    await act(async () => {
      await linked.getState().loadPrinters();
      await settled();
    });
    expect(linked.getState().delivery).toBe("bambu_connect");
    expect(linked.getState().printerLan?.linked).toBe(true);
    // The person's choice stands at the next read.
    await act(async () => {
      linked.getState().setDelivery("simulated_printer");
      await linked.getState().loadPrinters();
      await settled();
    });
    expect(linked.getState().delivery).toBe("simulated_printer");
    cleanup();
    const not = await open({ printer_lan_get: setup(false) }, null);
    await act(async () => {
      await not.getState().loadPrinters();
      await settled();
    });
    expect(not.getState().delivery).toBe("simulated_printer");
  });
});

describe("the Settings printer card", () => {
  it("shows a linked printer's own state and says Hotend only listens; without a link, as before", async () => {
    await open({}, <SettingsPrinter />, { printers: [printer], printerLan: lan({ link: { state: "connected", reason: null, retry_in_s: null }, latest: status("printing") }) });
    expect(screen.getByTestId("settings-printer-real").textContent).toContain(S.chip.line(42, 30));
    expect(screen.getByText(H.printer.realLinked)).toBeTruthy();
    // The simulated way in the list keeps its tag; the printer card has none.
    expect(screen.getByText(H.printer.card).parentElement?.textContent).not.toContain(S.printerTag);
    cleanup();
    await open({}, <SettingsPrinter />, { printers: [printer], printerLan: null });
    expect(screen.queryByTestId("settings-printer-real")).toBeNull();
    expect(screen.getByText(H.printer.real)).toBeTruthy();
  });
});

describe("the review line for the outside holder", () => {
  it("marks the outside holder holds what the print needs as ok, and another report as a note", async () => {
    const warnings = [
      { severity: "warning", code: "outside_holder_matches", line: 0, message: "The printer reports TPU on the holder, as this print needs.", excerpt: "" },
      { severity: "warning", code: "outside_holder", line: 0, message: "The printer reports PLA on the holder. This print needs TPU there.", excerpt: "" },
    ];
    await open({ print_jobs: vi.fn(() => Promise.resolve([])) }, <PrintPanel />, {
      ...sliced,
      review: { ...sliced.review, warnings } as unknown as PrintReview,
      printers: [printer],
      printerLan: lan(),
    });
    const icon = (text: string) => screen.getByText(text).closest("p")?.querySelector("[data-status]")?.getAttribute("data-status");
    expect(icon("The printer reports TPU on the holder, as this print needs.")).toBe("ok");
    expect(icon("The printer reports PLA on the holder. This print needs TPU there.")).toBe("note");
  });
});
