import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter, Routes, Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { printTargets } from "@/host/print-target";
import { NozzleSelect, PlateSelect } from "@/host/sections";
import { SettingsScreen } from "@/host/Settings";
import { H } from "@/host/strings";
import type { Settings, SlicerInstallation } from "@/lib/core";

import { settled } from "./cable-box";
import { fakeClient } from "./fake-client";

afterEach(cleanup);

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
const defaults = { printer_id: "bambu-x2d", provider: null, material: { id: "petg-basic", family: "PETG" } } as Settings;

async function select(label: string, name: string) {
  fireEvent.click(screen.getByLabelText(label));
  const option = await screen.findByRole("option", { name });
  await act(async () => {
    fireEvent.pointerDown(option, { pointerType: "mouse", button: 0 });
    fireEvent.mouseDown(option, { button: 0 });
    fireEvent.pointerUp(option, { pointerType: "mouse", button: 0 });
    fireEvent.mouseUp(option, { button: 0 });
    fireEvent.click(option);
    await settled();
  });
}

describe("printer configuration", () => {
  it("uses the names, main nozzle reach and plate menu from the slicer tables", () => {
    const printers = read("../../../crates/hotend-slicer/profiles/printers.toml").split("[[printer]]").slice(1).map((block) => {
      const main = block.split("[[printer.nozzle]]").find((nozzle) => nozzle.includes('role = "main"')) ?? "";
      const reach = /reach = \{ x = \[0\.0, ([\d.]+)\], y = \[0\.0, ([\d.]+)\]/.exec(main);
      return { id: /^id = "([^"]+)"/m.exec(block)?.[1], name: /^name = "([^"]+)"/m.exec(block)?.[1], size: reach?.slice(1).map(Number) };
    });
    expect(printTargets.map(({ id, name, size }) => ({ id, name, size }))).toEqual(printers);
    const plates = read("../../../crates/hotend-slicer/profiles/system-profiles.toml").split("[[bed_type]]").slice(1).map((block) => ({
      id: /^id = "([^"]+)"/m.exec(block)?.[1],
      label: /^name = "([^"]+)"/m.exec(block)?.[1],
    }));
    expect(H.plates).toEqual(plates);
  });

  it("distinguishes assumed from confirmed 0.4 mm and never picks a plate for PETG", async () => {
    let stored = { ...defaults, nozzle_diameter_mm: null, plate_type: null } as Settings;
    const client = fakeClient({
      settings_get: async () => stored,
      settings_set: vi.fn(async (next: Settings) => { stored = next; return null; }),
    });
    render(
      <CoreContext value={client}>
        <HostProvider>
          <NozzleSelect />
          <PlateSelect />
        </HostProvider>
      </CoreContext>,
    );
    await screen.findByText(H.printer.petgNote);
    expect(screen.getByLabelText(H.printer.nozzle).textContent).toContain("assumed");
    expect(client.settings_set).not.toHaveBeenCalled();
    await select(H.printer.nozzle, "0.4 mm");
    expect(stored.nozzle_diameter_mm).toBe(0.4);
    expect(stored.plate_type).toBeNull();
    await select(H.printer.nozzle, H.printer.nozzleAssumed);
    expect(stored.nozzle_diameter_mm).toBeNull();
    await select(H.printer.plate, "Engineering Plate");
    expect(stored.plate_type).toBe("engineering");
    await select(H.printer.plate, "High Temp Plate");
    expect(stored.plate_type).toBe("high-temp");
  });

  it("shows slicer policy accurately and confirms a printer switch before saving a picked program", async () => {
    let stored = defaults;
    const installations = [
      { kind: "bambu-studio", name: "Bambu Studio", printers: ["bambu-x2d"], verdict: "warn", usable: true, path: "/bambu" },
      { kind: "prusa-slicer", name: "PrusaSlicer", printers: ["prusa-mk4s"], verdict: "allow", usable: true, path: "/prusa" },
    ] as SlicerInstallation[];
    const client = fakeClient({
      settings_get: async () => stored,
      slicers_list: async () => installations,
      file_pick: async () => "/picked",
      slicer_choose: vi.fn(async () => {
        stored = { ...defaults, printer_id: "prusa-mk4s" };
        return stored;
      }),
    });
    render(
      <MemoryRouter initialEntries={["/settings/slicer"]}>
        <CoreContext value={client}>
          <HostProvider>
            <Routes><Route path="/settings/:section" element={<SettingsScreen />} /></Routes>
          </HostProvider>
        </CoreContext>
      </MemoryRouter>,
    );
    const mk = await screen.findByTestId("slicer-prusa-slicer");
    expect(mk.querySelector('[data-status="ok"]')).not.toBeNull();
    expect(screen.getByText("Usable with a warning")).toBeTruthy();
    expect(screen.getByText(H.slicer.current(H.printer.card))).toBeTruthy();
    fireEvent.click(within(mk).getByText(H.slicer.choose));
    fireEvent.click(await screen.findByText(H.slicer.cancel));
    expect(client.slicer_choose).not.toHaveBeenCalled();
    fireEvent.click(within(mk).getByText(H.slicer.choose));
    fireEvent.click(await screen.findByText(H.slicer.switch("Original Prusa MK4S")));
    await screen.findByText(H.slicer.current("Original Prusa MK4S"));
    expect(client.slicer_choose).toHaveBeenCalledWith("prusa-slicer", "/picked");
  });
});
