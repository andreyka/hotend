// The spool position (Settings, Printer): the places the print settings plan with are offered,
// the auxiliary holder is not, and a choice changes the position only, nothing else of the spool.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { SPOOL_SLOTS, SpoolSelect } from "@/host/sections";
import { H } from "@/host/strings";
import type { Settings } from "@/lib/core";

import { settled } from "./cable-box";
import { fakeClient } from "./fake-client";

afterEach(cleanup);

async function show(slot: string) {
  const settings = { provider: null, spool: { slot, colour: "#ff8800", silk: true } } as unknown as Settings;
  const client = fakeClient({
    settings_get: vi.fn(() => Promise.resolve(settings)),
    settings_set: vi.fn(() => Promise.resolve(null)),
  });
  render(
    <CoreContext value={client}>
      <HostProvider>
        <SpoolSelect />
      </HostProvider>
    </CoreContext>,
  );
  await act(async () => {
    await settled();
  });
  return client;
}

async function open() {
  await act(async () => {
    fireEvent.click(screen.getByLabelText(H.printer.spool));
    await settled();
  });
  return screen.findAllByRole("option");
}

async function choose(name: string) {
  const option = await screen.findByRole("option", { name });
  await act(async () => {
    // As a pointer does it: Base UI chooses on the press and release, not on a bare click.
    fireEvent.pointerDown(option, { pointerType: "mouse", button: 0 });
    fireEvent.mouseDown(option, { button: 0 });
    fireEvent.pointerUp(option, { pointerType: "mouse", button: 0 });
    fireEvent.mouseUp(option, { button: 0 });
    fireEvent.click(option);
    await settled();
  });
}

describe("the spool position", () => {
  it("offers the AMS slots 1 to 16 and the outside holder of the main nozzle, not the auxiliary one", async () => {
    await show("1");
    expect(screen.getByLabelText(H.printer.spool).textContent).toContain("AMS slot 1");
    const names = (await open()).map((option) => option.textContent);
    expect(names).toEqual([...Array.from({ length: 16 }, (_, index) => `AMS slot ${index + 1}`), "Outside holder of the main nozzle"]);
    expect(SPOOL_SLOTS).not.toContain("external_auxiliary");
  });

  it("changes the position only, keeping the colour and silk", async () => {
    const client = await show("1");
    await open();
    await choose("Outside holder of the main nozzle");
    expect(client.settings_set).toHaveBeenCalledTimes(1);
    expect(vi.mocked(client.settings_set).mock.calls[0]?.[0].spool).toEqual({ slot: "external_main", colour: "#ff8800", silk: true });
  });

  it("shows a position set elsewhere that it does not offer, and offers the others", async () => {
    const client = await show("external_auxiliary");
    expect(screen.getByLabelText(H.printer.spool).textContent).toContain("Outside holder of the auxiliary nozzle");
    const names = (await open()).map((option) => option.textContent);
    expect(names[0]).toBe("Outside holder of the auxiliary nozzle");
    expect(names).toHaveLength(18);
    await choose("AMS slot 3");
    expect(vi.mocked(client.settings_set).mock.calls[0]?.[0].spool.slot).toBe("3");
  });
});
