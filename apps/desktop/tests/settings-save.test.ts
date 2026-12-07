// A save in Settings changes the named fields of the settings as they are stored now. A value
// changed elsewhere after the window read them (the command line sets the spool position) is
// kept when another field is saved later.
import { describe, expect, it, vi } from "vitest";

import { createHostStore } from "@/host/store";
import type { Settings } from "@/lib/core";

import { fakeClient } from "./fake-client";

function stored(slot: string): Settings {
  return {
    provider: null,
    plate_type: null,
    spool: { slot, colour: null, silk: false },
  } as unknown as Settings;
}

function setup() {
  let current = stored("1");
  const client = fakeClient({
    settings_get: vi.fn(() => Promise.resolve(structuredClone(current))),
    settings_set: vi.fn((next: Settings) => {
      current = structuredClone(next);
      return Promise.resolve(null);
    }),
  });
  const store = createHostStore(client);
  return {
    client,
    store,
    elsewhere: (change: (settings: Settings) => void) => change(current),
    now: () => current,
  };
}

describe("a save in Settings", () => {
  it("keeps a value changed elsewhere when another field is saved", async () => {
    const { client, store, elsewhere, now } = setup();
    await store.getState().load();
    expect(store.getState().settings?.spool.slot).toBe("1");
    // The command line puts the spool on the outside holder while the window is open.
    elsewhere((settings) => {
      settings.spool.slot = "external_main";
    });
    expect(await store.getState().change({ plate_type: "textured-pei" })).toBe(true);
    expect(client.settings_set).toHaveBeenCalledTimes(1);
    expect(now().spool.slot).toBe("external_main");
    expect(now().plate_type).toBe("textured-pei");
    expect(store.getState().settings?.spool.slot).toBe("external_main");
  });

  it("gives a function the settings as stored now", async () => {
    const { store, elsewhere, now } = setup();
    await store.getState().load();
    elsewhere((settings) => {
      settings.spool.colour = "#ff8800";
    });
    await store.getState().change((fresh) => ({ spool: { ...fresh.spool, slot: "3" } }));
    expect(now().spool).toEqual({ slot: "3", colour: "#ff8800", silk: false });
  });

  it("saves nothing before the settings were read", async () => {
    const { client, store } = setup();
    expect(await store.getState().change({ plate_type: "cool" })).toBe(false);
    expect(client.settings_set).not.toHaveBeenCalled();
  });
});
