// The first-start page, "Set up Hotend": only the AI key and the health check hold "Start
// designing" back; web research is an optional card that shows what is stored and stores
// nothing by itself. Saving an AI key stores its provider, and the page stays open.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "@/host/App";
import { H } from "@/host/strings";
import type { CoreClient, DoctorReport, Settings } from "@/lib/core";
import type { SearchSource, SearchSourceOption } from "@/lib/core/pending";

import { cableBoxClient, settled } from "./cable-box";

const AI_KEY = "not-a-real-key-1234";
const SEARCH_KEY = "not-a-real-search-key";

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
  const calls = {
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
    expect(page.textContent).toContain("Web research (optional)");
    expect(page.textContent).toContain(H.setup.researchLater);
    expect(screen.getByTestId("research-source-built_in").textContent).toContain("Save your AI key above first.");
    expect(page.textContent).not.toContain("choose an AI provider first");
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on").disabled).toBe(true);
    expect(calls.settings_set).not.toHaveBeenCalled();
    expect(calls.research_source_set).not.toHaveBeenCalled();
    expect(calls.research_consent_ask).not.toHaveBeenCalled();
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
