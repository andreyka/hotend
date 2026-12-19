// The first-start page, "Set up Hotend": only the AI key and the health check hold "Start
// designing" back; web research is an optional card that shows what is stored and stores
// nothing by itself. Saving an AI key stores its provider, and the page stays open.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "@/host/App";
import { H } from "@/host/strings";
import type { CoreClient, DoctorReport, Settings } from "@/lib/core";
import type { PrinterLanSetup, SearchSource, SearchSourceOption } from "@/lib/core/pending";

import { cableBoxClient, settled } from "./cable-box";

const AI_KEY = "not-a-real-key-1234";
const SEARCH_KEY = "not-a-real-search-key";
// An address of the range kept for documents, and a serial and a code that are no printer's.
const PRINTER = { ip: "192.0.2.10", serial: "NOTAREALSERIAL1" };
const ACCESS_CODE = "00000000";

// The router is the window's own, one for the whole file: each test starts at its first page.
async function toStart() {
  window.location.hash = "#/";
  await act(async () => {
    await settled();
    await settled();
  });
}
beforeEach(toStart);

/** What the health check answers on a computer where everything needed is there. */
const HEALTHY = {
  checks: [{ id: "secrets.file", label: "keys", status: "ok", detail: "", required: false, fix: null }],
  keys_from_environment: [],
  ok: true,
} as unknown as DoctorReport;
afterEach(cleanup);

/** A Hotend that was never set up: no provider, no key, no project, and what is saved. */
async function firstStart(more: Partial<CoreClient> = {}) {
  const base = await cableBoxClient({}).settings_get();
  let settings: Settings = { ...base, provider: null };
  let keys = 0;
  let source: SearchSource = "built_in";
  const options = (): SearchSourceOption[] =>
    (["built_in", "keenable", "tavily", "off"] as SearchSource[]).map((one) => ({
      source: one,
      available: one !== "built_in" || settings.provider !== null,
      reason: one === "built_in" && settings.provider === null ? "choose an AI provider first" : "",
      host: one === "keenable" ? "api.keenable.ai" : "",
      needs_key: one === "tavily",
      key_present: false,
      key_from_environment: false,
      key_store: "file",
      keyless: one === "keenable",
      suggested: false,
      chosen: one === source,
      agreed: false,
    }));
  let lan: PrinterLanSetup = {
    address: null,
    trust: "unconfirmed",
    ca_file: null,
    pin: null,
    access_code: "missing",
    access_code_store: "file",
    access_code_present: false,
    watching: false,
    linked: false,
    link: null,
  };
  const calls = {
    printer_lan_set: vi.fn((ip: string, serial: string) => {
      lan = { ...lan, address: { ip, serial } };
      return Promise.resolve(lan);
    }),
    printer_lan_key_set: vi.fn(() => {
      lan = { ...lan, access_code: "secret_store", access_code_present: true };
      return Promise.resolve(null);
    }),
    printer_watch_start: vi.fn(),
    settings_set: vi.fn((next: Settings) => {
      settings = next;
      return Promise.resolve(null);
    }),
    provider_key_set: vi.fn(() => {
      keys += 1;
      return Promise.resolve(null);
    }),
    research_source_set: vi.fn((next: SearchSource) => {
      source = next;
      return Promise.resolve(settings);
    }),
    research_consent_ask: vi.fn(),
    search_key_set: vi.fn(),
  };
  const client = cableBoxClient({
    projects_list: vi.fn(() => Promise.resolve([])),
    doctor_report: vi.fn(() => Promise.resolve(HEALTHY)),
    settings_get: vi.fn(() => Promise.resolve(settings)),
    provider_key_status: vi.fn(() => Promise.resolve(keys > 0)),
    research_source_options: vi.fn(() => Promise.resolve(options())),
    printer_lan_get: vi.fn(() => Promise.resolve(lan)),
    ...calls,
    ...more,
  } as Partial<CoreClient>);
  return { client, calls };
}

async function open(client: CoreClient) {
  const view = render(<App client={client} />);
  await act(async () => {
    await settled();
    await settled();
  });
  return view;
}

async function click(element: HTMLElement) {
  await act(async () => {
    fireEvent.click(element);
    await settled();
    await settled();
  });
}

async function saveAiKey() {
  fireEvent.change(await screen.findByTestId("key-field"), { target: { value: AI_KEY } });
  await click(screen.getByTestId("key-save"));
}

describe("Set up Hotend", () => {
  it("shows the stored research choice, asks for the AI key first, and stores nothing by itself", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    const page = screen.getByTestId("setup");
    expect(screen.queryByTestId("setup-reviewer")).toBeNull();
    expect(page.textContent).toContain("Web research (optional)");
    expect(page.textContent).toContain(H.setup.researchLater);
    expect(screen.getByTestId("research-source-built_in").textContent).toContain("Save your AI key above first.");
    expect(page.textContent).not.toContain("choose an AI provider first");
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on").disabled).toBe(true);
    expect(calls.settings_set).not.toHaveBeenCalled();
    expect(calls.research_source_set).not.toHaveBeenCalled();
    expect(calls.research_consent_ask).not.toHaveBeenCalled();
  });

  it("describes selective review on setup when a cloud designer will also review", async () => {
    const base = await cableBoxClient({}).settings_get();
    const review = { automatic: true, selective: true };
    const { client, calls } = await firstStart({
      settings_get: vi.fn(() => Promise.resolve({ ...base, provider: null, review })),
    });
    await open(client);
    const text = screen.getByTestId("setup-reviewer").textContent;
    expect(text).toContain(H.reviews.selectiveOn);
    expect(text).toContain(H.reviews.receives("Anthropic"));
    expect(text).toContain(H.reviews.spends);
    expect(text).not.toContain("checks each new design");
    expect(calls.settings_set).not.toHaveBeenCalled();
  });

  it.each([true, false])("shows a saved local reviewer on setup only when enabled (%s)", async (automatic) => {
    const base = await cableBoxClient({}).settings_get();
    const review = { automatic, provider: { kind: "ollama", model: "vision-local" } };
    const { client, calls } = await firstStart({
      settings_get: vi.fn(() => Promise.resolve({ ...base, provider: null, review })),
    });
    await open(client);
    expect(screen.queryByTestId("setup-reviewer")?.textContent ?? null).toBe(automatic ? H.reviews.localReceives : null);
    expect(calls.settings_set).not.toHaveBeenCalled();
  });

  it("stores the provider with the AI key, stays open, and the research card becomes usable", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    await saveAiKey();
    expect(calls.provider_key_set).toHaveBeenCalledWith("anthropic", AI_KEY);
    expect(calls.settings_set).toHaveBeenCalledTimes(1);
    expect(calls.settings_set.mock.calls[0]?.[0].provider?.kind).toBe("anthropic");
    expect(screen.getByTestId("setup")).toBeTruthy();
    expect(screen.getByTestId("research-source-built_in").textContent).not.toContain("Save your AI key");
    expect(screen.getByTestId("research-consent-built_in").textContent).toBe(H.research.notAgreed);
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on").disabled).toBe(false);
    // The key alone agreed to nothing.
    expect(calls.research_consent_ask).not.toHaveBeenCalled();
  });

  it("opens Home at the next start, when a provider is stored and there is no project", async () => {
    const { client } = await firstStart();
    await open(client);
    await saveAiKey();
    cleanup();
    await toStart();
    await open(client);
    expect(screen.queryByTestId("setup")).toBeNull();
    expect(screen.getByTestId("home")).toBeTruthy();
  });

  it("is not held back by a search key that is typed and not saved, and says so", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    await saveAiKey();
    expect(screen.queryByTestId("setup-unsaved")).toBeNull();
    const keenable = screen.getAllByRole("radio").find((radio) => radio.closest("label")?.contains(screen.getByTestId("research-source-keenable")));
    await click(keenable as HTMLElement);
    fireEvent.change(screen.getByTestId("research-key-keenable-field"), { target: { value: SEARCH_KEY } });
    expect(screen.getByTestId("setup-unsaved").textContent).toBe(H.setup.unsaved);
    const start = screen.getByTestId<HTMLButtonElement>("setup-start");
    expect(start.disabled).toBe(false);
    await click(start);
    expect(screen.getByTestId("home")).toBeTruthy();
    expect(calls.search_key_set).not.toHaveBeenCalled();
  });

  it("asks for the material, the plate and, if the person likes, the printer on the network", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    const page = screen.getByTestId("setup");
    expect(page.textContent).toContain("Bambu Lab X2D");
    expect(screen.getByRole("combobox", { name: H.printer.material })).toBeTruthy();
    expect(screen.getByRole("combobox", { name: H.printer.plate })).toBeTruthy();
    expect(page.textContent).toContain("Link your printer (optional)");
    const later = screen.getByTestId("printer-lan-later").textContent;
    expect(later).toContain("the simulated X2D stays until a printer is linked");
    expect(later).toContain("Hotend sends the printer nothing.");
    // Nothing that undoes something, and nothing was saved or started by showing the page.
    for (const id of ["printer-lan-forget", "printer-lan-code-remove", "printer-lan-forget-certificate", "printer-lan-stop", "printer-lan-none"]) {
      expect(screen.queryByTestId(id), id).toBeNull();
    }
    expect(calls.settings_set).not.toHaveBeenCalled();
    expect(calls.printer_lan_set).not.toHaveBeenCalled();
    expect(calls.printer_watch_start).not.toHaveBeenCalled();
  });

  it("says that the page about AI keys could not be opened, with its address from the shell", async () => {
    const answer = { kind: "internal", message: `no browser ${"x".repeat(900)}`, next_step: "Open https://console.anthropic.com/settings/keys in your browser." };
    const { client } = await firstStart({ open_link: vi.fn(() => Promise.reject(answer)) } as unknown as Partial<CoreClient>);
    await open(client);
    await click(screen.getByTestId("key-link"));
    const said = screen.getByTestId("key-link-failed");
    expect(said.textContent).toContain("Open https://console.anthropic.com/settings/keys in your browser.");
    expect(said.textContent?.length).toBeLessThan(400);
    // Text to copy, not another link that could fail.
    expect(said.querySelectorAll("a")).toHaveLength(0);
  });

  it("links a printer on the page and sends the code once", async () => {
    const { client, calls } = await firstStart();
    const view = await open(client);
    fireEvent.change(screen.getByTestId("printer-lan-ip"), { target: { value: PRINTER.ip } });
    fireEvent.change(screen.getByTestId("printer-lan-serial"), { target: { value: PRINTER.serial } });
    expect(screen.getByTestId("setup-unsaved")).toBeTruthy();
    await click(screen.getByTestId("printer-lan-save"));
    expect(calls.printer_lan_set).toHaveBeenCalledWith(PRINTER.ip, PRINTER.serial);
    expect(screen.queryByTestId("setup-unsaved")).toBeNull();
    fireEvent.change(screen.getByTestId("printer-lan-code-field"), { target: { value: ACCESS_CODE } });
    expect(screen.getByTestId("setup-unsaved")).toBeTruthy();
    await click(screen.getByTestId("printer-lan-code-save"));
    expect(calls.printer_lan_key_set).toHaveBeenCalledWith(ACCESS_CODE);
    expect(view.container.innerHTML).not.toContain(ACCESS_CODE);
    expect(screen.getByTestId("printer-lan-code").textContent).toBe(H.printerLan.codeSet);
    expect(screen.queryByTestId("printer-lan-code-remove")).toBeNull();
  });

  it("says what is wrong with an address in the card, and lets the person start all the same", async () => {
    const refusal = { kind: "invalid_input", message: "This is not an address on a local network.", next_step: "Read it from the printer's screen." };
    const { client } = await firstStart({ printer_lan_set: vi.fn(() => Promise.reject(refusal)) } as unknown as Partial<CoreClient>);
    await open(client);
    await saveAiKey();
    fireEvent.change(screen.getByTestId("printer-lan-ip"), { target: { value: PRINTER.ip } });
    fireEvent.change(screen.getByTestId("printer-lan-serial"), { target: { value: PRINTER.serial } });
    await click(screen.getByTestId("printer-lan-save"));
    expect(screen.getByTestId("printer-lan").textContent).toContain(refusal.message);
    const start = screen.getByTestId<HTMLButtonElement>("setup-start");
    expect(start.disabled).toBe(false);
    await click(start);
    expect(screen.getByTestId("home")).toBeTruthy();
  });

  it("limits the number of AI requests per message to the core's maximum of 100", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    await saveAiKey();
    await act(async () => {
      window.location.hash = "#/settings/ai";
      await settled();
      await settled();
    });
    const field = screen.getByLabelText<HTMLInputElement>(H.ai.effort);
    await act(async () => {
      fireEvent.focus(field);
      fireEvent.change(field, { target: { value: "150" } });
      fireEvent.blur(field);
      await settled();
    });
    expect(calls.settings_set.mock.calls.at(-1)?.[0].max_turns).toBe(100);
    expect(field.value).toBe("100");
    expect(screen.getByTestId("work-limit-note").textContent).toContain("100 AI requests per message");
  });

  it("keeps older settings unlimited until saved and stores request totals and USD as integer cents", async () => {
    const { client, calls } = await firstStart();
    const oldSettings = await client.settings_get();
    Reflect.deleteProperty(oldSettings, "max_message_requests");
    Reflect.deleteProperty(oldSettings, "max_message_cents");
    await open(client);
    await saveAiKey();
    await act(async () => {
      window.location.hash = "#/settings/ai";
      await settled();
      await settled();
    });
    expect(screen.getByTestId("message-limits").textContent).toContain("only for Anthropic models");
    const amount = screen.getByLabelText<HTMLInputElement>(H.ai.dollars);
    const count = screen.getByLabelText<HTMLInputElement>(H.ai.requests);
    const save = screen.getByRole<HTMLButtonElement>("button", { name: H.ai.saveLimits });
    const saves = calls.settings_set.mock.calls.length;
    expect([count.value, amount.value, save.disabled]).toEqual(["", "", true]);
    const enter = (input: HTMLInputElement, value: string) => fireEvent.change(input, { target: { value } });
    for (const invalid of ["0", "-1", "1.2", "1001", "1e2"]) {
      enter(count, invalid);
      expect(save.disabled).toBe(true);
    }
    enter(count, "1000");
    for (const invalid of ["0", "-0.01", "1.234", "10000.01", "12e1", "1,000.00"]) {
      enter(amount, invalid);
      expect(save.disabled).toBe(true);
    }
    expect(calls.settings_set).toHaveBeenCalledTimes(saves);
    enter(amount, "12,34");
    await click(save);
    expect(calls.settings_set.mock.calls.at(-1)?.[0]).toMatchObject({ max_message_requests: 1000, max_message_cents: 1234, max_turns: 24 });
    expect(amount.value).toBe("12.34");
    enter(amount, "0.01");
    await click(save);
    expect(calls.settings_set.mock.calls.at(-1)?.[0]).toMatchObject({ max_message_requests: 1000, max_message_cents: 1 });
    enter(count, "");
    enter(amount, "");
    await click(save);
    expect(calls.settings_set.mock.calls.at(-1)?.[0]).toMatchObject({ max_message_requests: null, max_message_cents: null });
  });

  it("opens again from Settings, and that changes no setting", async () => {
    const { client, calls } = await firstStart();
    await open(client);
    await saveAiKey();
    const saves = calls.settings_set.mock.calls.length;
    await act(async () => {
      window.location.hash = "#/settings/ai";
      await settled();
      await settled();
    });
    const link = screen.getByTestId("open-setup");
    expect(link.textContent).toBe("Set up Hotend");
    await click(link);
    expect(screen.getByTestId("setup")).toBeTruthy();
    expect(calls.settings_set).toHaveBeenCalledTimes(saves);
    expect(calls.research_source_set).not.toHaveBeenCalled();
  });
});
