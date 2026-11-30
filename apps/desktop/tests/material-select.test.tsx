// The material menu (Setup and Settings): the core's default material, Generic PLA, is an
// entry of its own, shown as chosen on the default and chosen again from another material,
// with the family and density the core gives it.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { MaterialSelect } from "@/host/sections";
import { H } from "@/host/strings";
import type { Settings } from "@/lib/core";

import { settled } from "./cable-box";
import { fakeClient } from "./fake-client";

afterEach(cleanup);

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");

/** The core's default material (crates/hotend-core/src/settings.rs, `Settings::default`). */
function coreDefault(): { id: string; family: string; density_g_cm3: number } {
  const source = read("../../../crates/hotend-core/src/settings.rs");
  const found = /material: MaterialContext \{\s*id: "([^"]+)"\.to_owned\(\),\s*family: "([^"]+)"\.to_owned\(\),\s*density_g_cm3: Some\(([0-9.]+)\)/.exec(source);
  const [, id, family, density] = found ?? [];
  if (id === undefined || family === undefined || density === undefined) {
    throw new Error("the core's default material was not found");
  }
  return { id, family, density_g_cm3: Number(density) };
}

async function show(material: Settings["material"]) {
  const settings = { provider: null, material } as unknown as Settings;
  const client = fakeClient({
    settings_get: vi.fn(() => Promise.resolve(settings)),
    settings_set: vi.fn(() => Promise.resolve(null)),
  });
  render(
    <CoreContext value={client}>
      <HostProvider>
        <MaterialSelect />
      </HostProvider>
    </CoreContext>,
  );
  await act(async () => {
    await settled();
  });
  return client;
}

/** The materials of the slicer table (crates/hotend-slicer/profiles/system-profiles.toml). */
function tableMaterials(): { id: string; family: string }[] {
  const table = read("../../../crates/hotend-slicer/profiles/system-profiles.toml");
  return table
    .split("[[printer.material]]")
    .slice(1)
    .map((block) => {
      const id = /^id = "([^"]+)"/m.exec(block)?.[1];
      const family = /^family = "([^"]+)"/m.exec(block)?.[1];
      if (id === undefined || family === undefined) throw new Error(`a material without id or family: ${block}`);
      return { id, family };
    });
}

describe("the material menu", () => {
  it("lists the materials of the slicer table, each with the table's family", () => {
    const menu = H.materials.map(({ id, family }) => ({ id, family }));
    const table = tableMaterials();
    expect(table.length).toBeGreaterThan(0);
    const byId = (a: { id: string }, b: { id: string }) => a.id.localeCompare(b.id);
    expect([...menu].sort(byId)).toEqual([...table].sort(byId));
  });

  it("has an entry for the core's default material, with its family and density", () => {
    const entry = H.materials.find((material) => material.id === coreDefault().id);
    expect(entry).toEqual({ ...coreDefault(), label: "Generic PLA" });
  });

  it("shows the default as chosen", async () => {
    await show({ ...coreDefault() } as Settings["material"]);
    expect(screen.getByLabelText(H.printer.material).textContent).toContain("Generic PLA");
  });

  it("chooses Generic PLA again from another material", async () => {
    const client = await show({ id: "pla-basic", family: "PLA", density_g_cm3: 1.24 } as Settings["material"]);
    expect(screen.getByLabelText(H.printer.material).textContent).toContain("PLA Basic");
    await act(async () => {
      fireEvent.click(screen.getByLabelText(H.printer.material));
      await settled();
    });
    const option = await screen.findByRole("option", { name: "Generic PLA" });
    await act(async () => {
      // As a pointer does it: Base UI chooses on the press and release, not on a bare click.
      fireEvent.pointerDown(option, { pointerType: "mouse", button: 0 });
      fireEvent.mouseDown(option, { button: 0 });
      fireEvent.pointerUp(option, { pointerType: "mouse", button: 0 });
      fireEvent.mouseUp(option, { button: 0 });
      fireEvent.click(option);
      await settled();
    });
    expect(client.settings_set).toHaveBeenCalledTimes(1);
    expect(vi.mocked(client.settings_set).mock.calls[0]?.[0].material).toEqual(coreDefault());
  });
});
