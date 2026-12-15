// "Turn on web research" next to an answer that would have looked something up with research
// off. The window learns it from the agent's structured marker (`research_needed` on a
// `text_delta` without text), never from the answer's words, and asks for the agreement in
// the shell's own dialog (`research_consent_ask`), as Settings does. What keeps it from
// being turned on is said beside the button, with a second button to Settings, AI model,
// Web research.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import { agentEvent, type RunEvent } from "@/lib/core";
import type { ResearchNeeded } from "@/lib/core/agent-events";
import type { PendingCommands, SearchSource, SearchSourceOption } from "@/lib/core/pending";
import { Conversation, ResearchAction } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { reduceRun, rememberedRun, rememberRun, startRun } from "@/hotend/run";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";

import { cableBoxClient, PROJECT, settled } from "./cable-box";
import { fakeClient } from "./fake-client";
import { standInPending } from "./fake-pending";

afterEach(cleanup);

const LOOKUP = "the outline of the phone's camera plateau";

const option = (source: SearchSource, change: Partial<SearchSourceOption> = {}): SearchSourceOption => ({
  source,
  available: true,
  reason: "",
  host: source === "keenable" ? "api.keenable.ai" : "",
  needs_key: false,
  key_present: false,
  key_from_environment: false,
  key_store: "keychain",
  keyless: source === "keenable",
  suggested: false,
  chosen: false,
  agreed: false,
  ...change,
});

const agent = (event: Record<string, unknown>): RunEvent => ({ kind: "agent", event }) as RunEvent;

describe("the research marker", () => {
  it("is read from the event's own field, not from the text", () => {
    expect(agentEvent({ type: "text_delta", text: "", research_needed: { lookup: LOOKUP, state: "needs_consent", source: "keenable" } })).toEqual({
      type: "text_delta",
      text: "",
      researchNeeded: { lookup: LOOKUP, state: "needs_consent", source: "keenable" },
    });
    // An older agent that does not say why: the reason is unknown.
    expect(agentEvent({ type: "text_delta", text: "", research_needed: { lookup: LOOKUP } })).toMatchObject({
      researchNeeded: { lookup: LOOKUP, state: null, source: null },
    });
    // The words alone are not a marker.
    expect(agentEvent({ type: "text_delta", text: `web research is off: ${LOOKUP}` })).toEqual({
      type: "text_delta",
      text: `web research is off: ${LOOKUP}`,
      researchNeeded: null,
    });
    for (const odd of [null, "x", [LOOKUP], 3]) {
      expect(agentEvent({ type: "text_delta", text: "a", research_needed: odd })).toMatchObject({ researchNeeded: null });
    }
    expect(agentEvent({ type: "text_delta", text: "", research_needed: { lookup: "y".repeat(500) } })).toMatchObject({
      researchNeeded: { lookup: "y".repeat(200), state: null, source: null },
    });
  });

  it("stays with the run and leaves its text as it was", () => {
    let run = startRun("r1", PROJECT);
    run = reduceRun(run, agent({ type: "text_delta", text: "The case is ready.\nweb research is off: x" }));
    expect(run.research).toBeNull();
    run = reduceRun(run, agent({ type: "text_delta", text: "", research_needed: { lookup: LOOKUP, state: "needs_consent", source: "built_in" } }));
    run = reduceRun(run, agent({ type: "usage", tool_calls: 3, input_tokens: 1, output_tokens: 1 }));
    run = reduceRun(run, { kind: "finished", stop_reason: "done", error: null });
    expect(run.research).toEqual({ lookup: LOOKUP, state: "needs_consent", source: "built_in" });
    expect(run.text).toBe("The case is ready.\nweb research is off: x");
  });
});

function Where() {
  const location = useLocation();
  return <p data-testid="where">{`${location.pathname} ${JSON.stringify(location.state)}`}</p>;
}

const NEEDS_CONSENT: ResearchNeeded = { lookup: LOOKUP, state: "needs_consent", source: "keenable" };

async function showAction(pending: PendingCommands, need: ResearchNeeded = NEEDS_CONSENT) {
  render(
    <MemoryRouter initialEntries={["/hotend/p/p1/design"]}>
      <CoreContext value={fakeClient({})}>
        <PendingContext value={pending}>
          <Routes>
            <Route path="/hotend/p/p1/design" element={<ResearchAction need={need} />} />
            <Route path="/settings/ai" element={<Where />} />
          </Routes>
        </PendingContext>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
  });
}

async function click(element: HTMLElement) {
  await act(async () => {
    fireEvent.click(element);
    await settled();
  });
}

describe("Turn on web research", () => {
  it("asks for the agreement in the shell's own dialog for the chosen source", async () => {
    const options = [option("built_in"), option("keenable", { chosen: true }), option("off")];
    const ask = vi.fn(() => Promise.resolve({ agreed: true, options }));
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    expect(screen.getByTestId("research-action").textContent).toContain(S.talk.research.why(LOOKUP));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith("keenable");
    expect(screen.getByRole("status").textContent).toBe(S.talk.research.on);
    expect(screen.queryByTestId("research-turn-on-here")).toBeNull();
  });

  it("says that research stays off when the person does not agree", async () => {
    const options = [option("built_in", { chosen: true }), option("off")];
    const ask = vi.fn(() => Promise.resolve({ agreed: false, options }));
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).toHaveBeenCalledWith("built_in");
    expect(screen.getByRole("status").textContent).toBe(S.talk.research.declined);
    // It can be asked again.
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on-here").disabled).toBe(false);
  });

  it("says where the question is while the dialog is open", async () => {
    const options = [option("keenable", { chosen: true })];
    let answer: (agreed: boolean) => void = () => undefined;
    const ask = vi.fn(
      () =>
        new Promise<{ agreed: boolean; options: typeof options }>((resolve) => {
          answer = (agreed) => {
            resolve({ agreed, options });
          };
        }),
    );
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(screen.getByRole("status").textContent).toBe(
      "Hotend is asking you in a window of its own. If you do not see it, look behind this one.",
    );
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on-here").disabled).toBe(true);
    await act(async () => {
      answer(true);
      await settled();
    });
    expect(screen.getByRole("status").textContent).toBe(S.talk.research.on);
  });

  it("says research is on, asking nothing, when it was agreed since the answer", async () => {
    const options = [option("keenable", { chosen: true, agreed: true })];
    const ask = vi.fn();
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).not.toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toBe("Web research is on. You can ask Hotend to check these details online.");
    expect(screen.queryByTestId("where")).toBeNull();
  });

  it("asks for the agreement too when an older agent does not say why", async () => {
    const options = [option("built_in", { chosen: true })];
    const ask = vi.fn(() => Promise.resolve({ agreed: true, options }));
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }), {
      lookup: LOOKUP,
      state: null,
      source: null,
    });
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).toHaveBeenCalledWith("built_in");
  });

  it.each([
    ["the chosen source is off", [option("built_in"), option("off", { chosen: true })], S.talk.research.reasons.noSource],
    ["the chosen source cannot be used", [option("built_in", { chosen: true, available: false, reason: "no search" })], "No search."],
    ["it cannot be used and nobody says why", [option("built_in", { chosen: true, available: false })], S.talk.research.reasons.unusable],
    ["nothing is chosen", [option("built_in"), option("off")], S.talk.research.reasons.noSource],
  ])("says why, with a button to the settings, when %s", async (_, options, reason) => {
    const ask = vi.fn();
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).not.toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toBe(reason);
    // The page is left only by the person's own click.
    expect(screen.queryByTestId("where")).toBeNull();
    await click(screen.getByTestId("research-settings-here"));
    expect(screen.getByTestId("where").textContent).toBe('/settings/ai {"from":"/hotend/p/p1/design","focus":"web-research"}');
  });

  it.each([
    [
      "another dialog is open",
      { kind: "busy", message: "a confirmation is waiting for an answer in the Hotend dialog", next_step: "Answer the dialog first." },
      "A confirmation is waiting for an answer in the Hotend dialog. Answer the dialog first.",
    ],
    [
      "the dialog cannot be shown",
      { kind: "not_configured", message: "this Hotend has no window to ask in", next_step: "Agree in the Hotend application." },
      "This Hotend has no window to ask in. Agree in the Hotend application.",
    ],
  ])("says why beside the button when %s, and can be pressed again", async (_, error, said) => {
    const options = [option("built_in", { chosen: true })];
    const ask = vi.fn(() => Promise.reject(error));
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(screen.getByRole("status").textContent).toBe(said);
    expect(screen.queryByTestId("where")).toBeNull();
    expect(screen.getByTestId("research-settings-here").textContent).toBe("Web research settings");
    expect(screen.getByTestId<HTMLButtonElement>("research-turn-on-here").disabled).toBe(false);
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).toHaveBeenCalledTimes(2);
  });

  it("shows an error as one clipped line of plain text", async () => {
    const error = { kind: "internal", message: `broken\nline ${"x".repeat(900)}`, next_step: "" };
    await showAction(standInPending({ research_source_options: vi.fn(() => Promise.reject(error)) }));
    await click(screen.getByTestId("research-turn-on-here"));
    const said = screen.getByRole("status").textContent ?? "";
    expect(said.startsWith("Broken line xxx")).toBe(true);
    expect(said.length).toBeLessThan(310);
  });

  it("says why when the shell does not carry the commands", async () => {
    await showAction(standInPending({}));
    await click(screen.getByTestId("research-turn-on-here"));
    expect(screen.getByRole("status").textContent).not.toBe("");
    expect(screen.queryByTestId("where")).toBeNull();
    expect(screen.getByTestId("research-settings-here")).toBeTruthy();
  });
});

describe("research that is off for another reason", () => {
  it.each([
    ["off", "off", S.talk.research.chooseSource, S.talk.research.reasons.noSource],
    ["off", "built_in", S.talk.research.settings, S.talk.research.reasons.off],
    ["needs_key", "tavily", S.talk.research.settings, S.talk.research.reasons.needs_key],
    ["provider_refused", "built_in", S.talk.research.settings, S.talk.research.reasons.provider_refused],
    ["unsupported_provider", "built_in", S.talk.research.settings, S.talk.research.reasons.unsupported_provider],
  ])("%s (source %s) says why and opens the settings, asking nothing", async (state, source, label, reason) => {
    const ask = vi.fn();
    const options = vi.fn();
    await showAction(standInPending({ research_source_options: options, research_consent_ask: ask }), { lookup: LOOKUP, state, source });
    expect(screen.queryByTestId("research-turn-on-here")).toBeNull();
    expect(screen.getByTestId("research-action").textContent).toContain(reason);
    const button = screen.getByTestId("research-settings-here");
    expect(button.textContent).toBe(label);
    await click(button);
    expect(ask).not.toHaveBeenCalled();
    expect(options).not.toHaveBeenCalled();
    expect(screen.getByTestId("where").textContent).toBe('/settings/ai {"from":"/hotend/p/p1/design","focus":"web-research"}');
  });

  it.each(["budget_used", "stopped"])("%s only says the allowance is used up", async (state) => {
    const ask = vi.fn();
    await showAction(standInPending({ research_consent_ask: ask }), { lookup: LOOKUP, state, source: "built_in" });
    const action = screen.getByTestId("research-action");
    expect(action.textContent).toContain(S.talk.research.reasons.budget);
    expect(action.querySelector("button")).toBeNull();
    expect(screen.queryByText(S.talk.research.on)).toBeNull();
  });

  it("keeps the reason with the run's memory across a reload", () => {
    const need: ResearchNeeded = { lookup: LOOKUP, state: "budget_used", source: "built_in" };
    rememberRun({ ...startRun("r-mem", PROJECT), status: "done", research: need });
    expect(rememberedRun("r-mem")?.research).toEqual(need);
  });
});

describe("the conversation", () => {
  async function open(pending: PendingCommands): Promise<HotendStore> {
    let store: HotendStore | null = null;
    function Grab() {
      const found = useHotendStore();
      useEffect(() => {
        store = found;
      }, [found]);
      const ready = useHotend((s) => s.project !== null);
      return ready ? <Conversation projectId={PROJECT} /> : null;
    }
    render(
      <MemoryRouter>
        <CoreContext value={cableBoxClient({})}>
          <PendingContext value={pending}>
            <HostProvider>
              <HotendProvider>
                <Grab />
              </HotendProvider>
            </HostProvider>
          </PendingContext>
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

  it("marks a truncated answer only on the agent's structured event, including after reopening", async () => {
    const store = await open(standInPending({}));
    const text = "answer_cut";
    const partial = reduceRun(startRun("r-cut", PROJECT), agent({ type: "text_delta", text }));
    act(() => store.setState({ run: partial }));
    expect(screen.queryByTestId("answer-cut")).toBeNull();
    const cut = reduceRun(partial, agent({ type: "answer_cut" }));
    const finished = reduceRun(cut, { kind: "finished", stop_reason: "done", error: null });
    act(() => store.setState({ run: finished }));
    expect(screen.getByTestId("answer-cut").textContent).toBe(S.talk.answerCut);
    expect(screen.queryByTestId("run-caption")).toBeNull();
    expect(screen.getByTestId("live-run").textContent).toContain(text);

    rememberRun(finished);
    const project = store.getState().project;
    if (!project) throw new Error("Expected the project to be open");
    const entry = { id: 77, at_ms: 100, text, role: "assistant", remembered: true, run_id: finished.runId };
    act(() => store.setState({ run: null, project: { ...project, transcript: [entry] } }));
    expect(screen.getByTestId("stored-answer").textContent).toContain(text);
    expect(screen.getByTestId("answer-cut").textContent).toBe(S.talk.answerCut);
  });

  it("shows the action next to the answer that carries the marker, and only there", async () => {
    const options = [option("keenable", { chosen: true })];
    const ask = vi.fn(() => Promise.resolve({ agreed: true, options }));
    const store = await open(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }));
    let run = reduceRun(startRun("r-phone", PROJECT), agent({ type: "text_delta", text: "The case is built from the maker's drawing." }));
    await act(async () => {
      store.setState({ run });
      await settled();
    });
    // No marker: no action.
    expect(screen.queryByTestId("research-action")).toBeNull();
    run = reduceRun(run, agent({ type: "text_delta", text: "", research_needed: { lookup: LOOKUP, state: "needs_consent", source: "keenable" } }));
    await act(async () => {
      store.setState({ run });
      await settled();
    });
    // Not while the run is still going.
    expect(screen.queryByTestId("research-action")).toBeNull();
    run = reduceRun(run, { kind: "finished", stop_reason: "done", error: null });
    await act(async () => {
      store.setState({ run });
      await settled();
    });
    const live = screen.getByTestId("live-run");
    const action = screen.getByTestId("research-action");
    expect(live.contains(action)).toBe(true);
    expect(action.textContent).toContain("Web research is optional.");
    expect(ask).not.toHaveBeenCalled();
    expect((document.getElementById("hotend-composer") as HTMLTextAreaElement).disabled).toBe(false);
    await click(screen.getByTestId("research-turn-on-here"));
    expect(ask).toHaveBeenCalledWith("keenable");
  });
});
