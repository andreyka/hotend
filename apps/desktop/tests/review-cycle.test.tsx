// The builder and reviewer cycle in the window: its progress line with Stop, a message typed
// while it runs, what the conversation shows of it, why no review started, and the reviewer's
// settings. The core's side is scripted here.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, type ReactNode } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import { AiSection, firstModel } from "@/host/sections";
import { DesignReviews } from "@/host/Settings";
import { H } from "@/host/strings";
import { chatLock } from "@/hotend/chats";
import { Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { cycleLine, doubtLines, type CycleState } from "@/hotend/cycle";
import { STOP_RECHECK_MS, type HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import type { CoreClient, CycleStep, CycleSummary, ProjectDetail, Settings, ShellEvent, TranscriptEntry, Value } from "@/lib/core";

import { cableBoxClient, detail, PROJECT, settled } from "./cable-box";
import { standInPending } from "./fake-pending";

afterEach(cleanup);
beforeEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
});

const CYCLE = "cycle-1";
const SETTINGS = {
  provider: { kind: "anthropic" as const, model: "claude-opus-5-5" },
  printer_id: "bambu-x2d",
  material: { id: "pla-basic", family: "PLA" },
  max_turns: 24,
  slicer_executables: {},
  plate_type: null,
  nozzle_diameter_mm: null,
  spool: { slot: "1", colour: null, silk: false },
} as unknown as Settings;

const said = (step: CycleStep, chat_id = PROJECT): ShellEvent => ({ channel: "review_cycle", project_id: PROJECT, chat_id, cycle_id: CYCLE, step });
const looking: CycleStep = { step: "reviewing", version: 2, round: 1, rounds: 3 };
const ended = (end = "stopped"): CycleStep => ({
  step: "ended",
  summary: { end, sentence: "You stopped the reviewer.", from: 2, to: 2, reviews: 0, fixes: 0, found: 0, open: [], questions: [], input_tokens: 0, output_tokens: 0 } satisfies CycleSummary,
});
const line = (id: number, role: string, text: string): TranscriptEntry => ({ id, run_id: `r${id}`, role, text, at_ms: Date.now() + id, remembered: true });

async function wait() {
  await act(async () => {
    await settled();
    await settled();
  });
}

async function shown(client: CoreClient, view: () => ReactNode): Promise<HotendStore> {
  let store: HotendStore | null = null;
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      store = found;
    }, [found]);
    const ready = useHotend((s) => s.project !== null);
    return ready ? view() : null;
  }
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <PendingContext value={standInPending({})}>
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

/** The project with more lines in its conversation, and a cycle in progress or none. */
function project(entries: TranscriptEntry[] = [], cycle: ProjectDetail["cycle"] = null): ProjectDetail {
  return { ...detail, transcript: [...detail.transcript, ...entries], cycle };
}

async function open(more: Partial<CoreClient> = {}) {
  const client = cableBoxClient({
    settings_get: vi.fn(() => Promise.resolve(SETTINGS)),
    provider_key_status: vi.fn(() => Promise.resolve(true)),
    chat_attachment_list: vi.fn(() => Promise.resolve([])),
    message_send: vi.fn(() => Promise.resolve({ run_id: "run-9" })),
    run_cancel: vi.fn(() => Promise.resolve(true)),
    ...more,
  } as Partial<CoreClient>);
  const store = await shown(client, () => <Conversation projectId={PROJECT} />);
  const tell = async (event: ShellEvent) => {
    act(() => {
      store.getState().receive(event);
    });
    await wait();
  };
  return { client, store, tell };
}

const box = () => document.getElementById("hotend-composer") as HTMLTextAreaElement;
async function type(text: string) {
  await act(async () => {
    fireEvent.change(box(), { target: { value: text } });
    fireEvent.keyDown(box(), { key: "Enter" });
    await settled();
  });
}
async function click(id: string) {
  await act(async () => {
    fireEvent.click(screen.getByTestId(id));
    await settled();
    await settled();
  });
}

describe("the reviewer's cycle in a conversation", () => {
  it("says each step in one line", () => {
    const at = (step: CycleStep | null, stopping = false): string => cycleLine({ id: CYCLE, chatId: PROJECT, step, stopping } satisfies CycleState);
    expect(at(looking)).toBe("Reviewer: looking at version 2 (round 1 of 3)");
    expect(at({ step: "reviewing", version: 5, round: 4, rounds: 3 })).toBe("Reviewer: last look at version 5");
    expect(at({ step: "reviewing", version: 2, round: 1, rounds: 0 })).toBe("Reviewer: looking at version 2");
    expect(at({ step: "fixing", version: 2, round: 1, rounds: 3, doubts: 2, run_id: "r" })).toBe("Designer: working on 2 doubts");
    expect(at({ step: "fixing", version: 2, round: 1, rounds: 3, doubts: 1, run_id: "r" })).toBe("Designer: working on 1 doubt");
    expect(at({ step: "preparing", version: 2 })).toBe(at(null));
    expect(at(looking, true)).toBe(S.review.stopping);
  });

  it("is shown with Stop until it ends, and reads the conversation again with its steps", async () => {
    const { client, tell } = await open();
    expect(screen.queryByTestId("review-cycle")).toBeNull();
    const reads = vi.mocked(client.project_get).mock.calls.length;
    await tell(said(looking));
    expect(screen.getByTestId("review-line").textContent).toBe("Reviewer: looking at version 2 (round 1 of 3)");
    expect(vi.mocked(client.project_get).mock.calls.length).toBe(reads + 1);
    await click("review-stop");
    expect(client.run_cancel).toHaveBeenCalledWith(CYCLE);
    expect(screen.getByTestId("review-line").textContent).toBe(S.review.stopping);
    await tell(said(ended()));
    expect(screen.queryByTestId("review-cycle")).toBeNull();
    // A late step of the ended cycle brings nothing back.
    await tell(said(looking));
    expect(screen.queryByTestId("review-cycle")).toBeNull();
  });

  it("asks before a message stops it, and sends the message once it has ended", async () => {
    const { client, tell } = await open();
    await tell(said(looking));
    await type("Make it taller.");
    expect(client.message_send).not.toHaveBeenCalled();
    expect(client.run_cancel).not.toHaveBeenCalled();
    expect(screen.getByTestId("review-ask").textContent).toContain("The reviewer is still working. Stop it and send?");
    await click("review-wait");
    expect(screen.queryByTestId("review-ask")).toBeNull();
    expect(box().value).toBe("Make it taller.");
    await type("Make it taller.");
    await click("review-stop-send");
    expect(client.run_cancel).toHaveBeenCalledWith(CYCLE);
    expect(client.message_send).not.toHaveBeenCalled();
    await tell(said(ended()));
    expect(client.message_send).toHaveBeenCalledTimes(1);
    expect(vi.mocked(client.message_send).mock.calls[0]?.[2]).toBe("Make it taller.");
    expect(box().value).toBe("");
  });

  it("keeps the message when the reviewer cannot be stopped", async () => {
    const { client, tell } = await open({
      run_cancel: vi.fn(() => Promise.reject({ kind: "internal", message: "no" })),
      project_get: vi.fn(() => Promise.resolve(project([], { cycle_id: CYCLE, chat_id: PROJECT, step: looking }))),
    });
    await tell(said(looking));
    await type("Make it taller.");
    await click("review-stop-send");
    expect(client.message_send).not.toHaveBeenCalled();
    expect(box().value).toBe("Make it taller.");
    expect(screen.getByTestId<HTMLButtonElement>("review-stop").disabled).toBe(false);
  });

  it("sends the message when the stop failed because it had ended", async () => {
    const { client, tell } = await open({ run_cancel: vi.fn(() => Promise.reject({ kind: "internal", message: "no" })) });
    await tell(said(looking));
    await type("Make it taller.");
    await click("review-stop-send");
    expect(screen.queryByTestId("review-cycle")).toBeNull();
    expect(client.message_send).toHaveBeenCalledTimes(1);
  });

  it("does not wait for ever when the word of its end is lost", async () => {
    let going = true;
    const { client, tell } = await open({
      project_get: vi.fn(() => Promise.resolve(project([], going ? { cycle_id: CYCLE, chat_id: PROJECT, step: looking } : null))),
    });
    await tell(said(looking));
    await type("Make it taller.");
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      await click("review-stop-send");
      // Asked once while it goes on: the window waits.
      await act(async () => {
        vi.advanceTimersByTime(STOP_RECHECK_MS);
        await settled();
      });
      expect(client.message_send).not.toHaveBeenCalled();
      expect(screen.getByTestId("review-line").textContent).toBe(S.review.stopping);
      going = false;
      await act(async () => {
        vi.advanceTimersByTime(STOP_RECHECK_MS);
        await settled();
        await settled();
      });
      expect(screen.queryByTestId("review-cycle")).toBeNull();
      expect(client.message_send).toHaveBeenCalledTimes(1);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("is found again by a window that was loaded meanwhile, and dropped when the core has none", async () => {
    let going = true;
    const { store } = await open({
      project_get: vi.fn(() => Promise.resolve(project([], going ? { cycle_id: CYCLE, chat_id: PROJECT, step: looking } : null))),
    });
    expect(screen.getByTestId("review-line").textContent).toContain("looking at version 2");
    going = false;
    act(() => {
      store.getState().receive({ channel: "lagged", missed: 3 });
    });
    await wait();
    expect(screen.queryByTestId("review-cycle")).toBeNull();
  });

  it("shows its first line and the doubts when they are written, not only at its end", async () => {
    const entries: TranscriptEntry[] = [];
    const { tell } = await open({ project_get: vi.fn(() => Promise.resolve(project([...entries]))) });
    entries.push(line(101, "review_note", "The reviewer is on."));
    await tell(said(looking));
    expect(screen.getByTestId("review-note").textContent).toContain("The reviewer is on.");
    entries.push(line(102, "reviewer", 'This message is from Hotend.\n1. general: "Too thin" (risk)\n'));
    await tell(said({ step: "fixing", version: 2, round: 1, rounds: 3, doubts: 1, run_id: "r102" }));
    expect(screen.getByTestId("review-message").textContent).toContain('"Too thin"');
    expect(screen.getByTestId("review-line").textContent).toBe("Designer: working on 1 doubt");
    expect(screen.getByTestId("review-stop")).toBeTruthy();
  });

  it("says how it ended when it was stopped before the first review", async () => {
    const { tell } = await open();
    await tell(said({ step: "preparing", version: 2 }));
    await click("review-stop");
    await tell(said(ended()));
    expect(screen.getByTestId("no-review").textContent).toBe("You stopped the reviewer.");
  });

  it("locks the other chats of the project", () => {
    const cycles = { [PROJECT]: { id: CYCLE, chatId: "another", step: looking, stopping: false } };
    expect(chatLock({ run: null, project: detail, cycles })).toBe(S.chats.busy);
    expect(chatLock({ run: null, project: detail, cycles: { [PROJECT]: { ...cycles[PROJECT], chatId: PROJECT } } as Record<string, CycleState> })).toBeNull();
  });

  it("shows the reviewer's doubts and notes as its own, and never as the maker's or as formatted text", async () => {
    const message = 'This message is from Hotend, not from the maker.\n1. general: "Too thin **now**" (risk)\n2. general: "No hole" (missing)\n';
    const entries = [line(101, "reviewer", message), line(102, "assistant", "Done."), line(103, "review_note", 'The reviewer asks you:\n- "Is **it** for outside?"')];
    await open({ project_get: vi.fn(() => Promise.resolve(project(entries))) });
    const sent = screen.getByTestId("review-message");
    expect(sent.textContent).toContain(S.review.toDesigner);
    expect([...sent.querySelectorAll("li")].map((one) => one.textContent)).toEqual(doubtLines(message));
    expect(doubtLines(message)).toEqual(['general: "Too thin **now**" (risk)', 'general: "No hole" (missing)']);
    const note = screen.getByTestId("review-note");
    expect(note.textContent).toContain('- "Is **it** for outside?"');
    expect(note.querySelector("strong")).toBeNull();
    expect(sent.textContent).not.toContain(S.talk.you);
  });

  it("explains a skipped selective review without entering the correction cycle", async () => {
    const { tell } = await open();
    const line = "Selective review found no reason to call a reviewer.";
    await tell(said({ step: "waiting", why: "not_needed", line }));
    expect(screen.getByTestId("no-review").textContent).toBe(line);
    expect(screen.queryByTestId("review-cycle")).toBeNull();
  });

  it("says in one line why no review started, until the next message; nothing when it is off", async () => {
    const { tell } = await open();
    const why = "No review: there is no key for the reviewer's AI provider. You can add it in Settings.";
    await tell(said({ step: "preparing", version: 2 }));
    expect(screen.getByTestId("review-cycle")).toBeTruthy();
    await tell(said({ step: "waiting", why: "no_key", line: why }));
    expect(screen.queryByTestId("review-cycle")).toBeNull();
    expect(screen.getByTestId("no-review").textContent).toBe(why);
    await type("Go on.");
    expect(screen.queryByTestId("no-review")).toBeNull();
    await tell({ ...said({ step: "waiting", why: "off", line: "The reviewer is off." }), cycle_id: "cycle-2" } as ShellEvent);
    expect(screen.queryByTestId("no-review")).toBeNull();
  });
});

describe("the reviewer in the settings", () => {
  async function settingsWith(review: Value, provider: Settings["provider"] = SETTINGS.provider) {
    let settings = { ...SETTINGS, provider, review } as Settings;
    const settings_set = vi.fn((next: Settings) => {
      settings = next;
      return Promise.resolve(null);
    });
    const client = cableBoxClient({
      settings_get: vi.fn(() => Promise.resolve(settings)),
      settings_set,
      provider_key_status: vi.fn((kind: string) => Promise.resolve(kind === "anthropic")),
      doctor_report: vi.fn(() => Promise.resolve({ checks: [], keys_from_environment: [], ok: true })),
    } as unknown as Partial<CoreClient>);
    render(
      <MemoryRouter>
        <CoreContext value={client}>
          <PendingContext value={standInPending({})}>
            <HostProvider>
              <HotendProvider>
                <DesignReviews />
              </HotendProvider>
            </HostProvider>
          </PendingContext>
        </CoreContext>
      </MemoryRouter>,
    );
    await wait();
    return { settings_set, saved: () => settings.review as { [key: string]: Value } };
  }

  it("starts off and only saves an explicit opt-in", async () => {
    const { saved, settings_set } = await settingsWith(null);
    expect(screen.getByTestId("design-reviews-state").textContent).toBe(H.reviews.off);
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
    expect(settings_set).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText(H.reviews.turnOn));
    await wait();
    expect(saved()).toMatchObject({ automatic: true });
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.receives("Anthropic"));
  });

  it("lets the maker choose selective review before opting in and limit it to reporting", async () => {
    const { saved } = await settingsWith({ automatic: false, fix_rounds: 3 });
    fireEvent.click(screen.getByText(H.reviews.selective));
    await wait();
    expect(saved()).toMatchObject({ automatic: false, selective: true, fix_rounds: 3 });
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
    fireEvent.click(screen.getByText(H.reviews.turnOn));
    await wait();
    expect(saved()).toMatchObject({ automatic: true, selective: true, fix_rounds: 3 });
    expect(screen.getByTestId("design-reviews-state").textContent).toBe(H.reviews.selectiveOn);
    expect(screen.getByTestId("reviewer-about").textContent).toContain(H.reviews.selectiveRepair);
    expect(screen.queryByText(H.reviews.roundsNote(3))).toBeNull();
    fireEvent.click(screen.getByText(H.reviews.reportOnly));
    await wait();
    expect(saved()).toMatchObject({ automatic: true, selective: true, fix_rounds: 0 });
    expect(screen.getByTestId("reviewer-about").textContent).toContain(H.reviews.selectiveReport);
    fireEvent.click(screen.getByText(H.reviews.allowRepair));
    await wait();
    expect(saved().fix_rounds).toBe(1);
    fireEvent.click(screen.getByText(H.reviews.every));
    await wait();
    expect(saved()).toMatchObject({ automatic: true, selective: false, fix_rounds: 1 });
    expect(screen.getByTestId("reviewer-about").textContent).toContain(H.reviews.roundsNote(1));
  });

  it("allows report only to be set before the first selective review", async () => {
    const { saved } = await settingsWith({ automatic: null, selective: true });
    fireEvent.click(screen.getByText(H.reviews.reportOnly));
    await wait();
    expect(saved()).toMatchObject({ automatic: null, selective: true, fix_rounds: 0 });
    expect(screen.getByText(H.reviews.beforeOptIn)).toBeTruthy();
    fireEvent.click(screen.getByText(H.reviews.turnOn));
    await wait();
    expect(saved()).toMatchObject({ automatic: true, selective: true, fix_rounds: 0 });
    expect(screen.getByTestId("reviewer-about").textContent).toContain(H.reviews.selectiveReport);
  });

  it("shows who receives what, the rounds, and the core's sentences of cost and limits", async () => {
    await settingsWith({ automatic: true, about: ["One review costs about 5 to 15 cents.", "In 24 hours at most 60 reviews."] });
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.receives("Anthropic"));
    const about = screen.getByTestId("reviewer-about").textContent;
    expect(about).toContain("One round is one review and one more answer of the designer, like a message of yours. A message of yours then takes at most 4 reviews.");
    expect(about).toContain("It runs by itself and spends on your key.");
    expect(about).toContain("One review costs about 5 to 15 cents.");
    expect(about).toContain("In 24 hours at most 60 reviews.");
    expect(screen.queryByTestId("reviewer-model")).toBeNull();
  });

  it("takes another provider's model, names that provider and asks for its key", async () => {
    const { saved } = await settingsWith({ automatic: true, fix_rounds: 2 });
    await act(async () => {
      fireEvent.click(screen.getByText(H.reviews.another));
      await settled();
      await settled();
    });
    expect(saved()).toMatchObject({ fix_rounds: 2, provider: { kind: "anthropic" } });
    const own = screen.getByTestId("reviewer-model");
    expect(own.textContent).toContain(H.providers.ollama);
    await act(async () => {
      fireEvent.click(screen.getByText(H.providers.google));
      await settled();
      await settled();
    });
    expect(saved()).toMatchObject({ provider: { kind: "google" } });
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.receives(H.providers.google));
    // No key of that provider is stored: the field asks for one.
    expect(await screen.findByTestId("key-field")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByText(H.reviews.same));
      await settled();
      await settled();
    });
    expect(saved()).toMatchObject({ provider: null, fix_rounds: 2 });
  });

  it("offers Gemini 4 Neon to the reviewer alone, with the day its name was read", async () => {
    const { saved } = await settingsWith({ automatic: true, provider: { kind: "google", model: "gemini-2.5-pro" }, fix_rounds: 3, about: [] });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: H.ai.suggestions }));
      await settled();
    });
    expect(screen.getByTestId("reviewer-only-source").textContent).toContain("gemini-4-neon: as of December 10, 2026, from Google's public documentation");
    await act(async () => {
      fireEvent.click(screen.getByRole("menuitem", { name: "gemini-4-neon" }));
      await settled();
    });
    expect(saved().provider).toEqual({ kind: "google", model: "gemini-4-neon" });
    cleanup();
    // The designer's own list does not know it.
    render(
      <CoreContext value={cableBoxClient({ provider_key_status: vi.fn(() => Promise.resolve(true)) } as unknown as Partial<CoreClient>)}>
        <PendingContext value={standInPending({})}>
          <HostProvider>
            <AiSection value={{ kind: "google", model: "gemini-2.5-pro" }} onChange={vi.fn()} scripted={false} />
          </HostProvider>
        </PendingContext>
      </CoreContext>,
    );
    await act(async () => {
      await settled();
      fireEvent.click(screen.getByRole("button", { name: H.ai.suggestions }));
      await settled();
    });
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).not.toContain("gemini-4-neon");
    expect(firstModel("google")).not.toBe("gemini-4-neon");
    expect(firstModel("google", true)).toBe("gemini-4-neon");
  });

  it("keeps an Ollama designer out of review until a vision model is explicitly saved", async () => {
    const { saved, settings_set } = await settingsWith({ automatic: true, fix_rounds: 0 }, { kind: "ollama", model: "designer" });
    expect(screen.getByTestId("reviewer-local").textContent).toBe(H.reviews.localDesigner);
    expect(screen.getByTestId("design-reviews-state").textContent).toBe(H.reviews.waiting);
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
    expect(screen.getByTestId("reviewer-about").textContent).not.toContain(H.reviews.spends);
    fireEvent.click(screen.getByText(H.reviews.another));
    await wait();
    const input = screen.getByTestId<HTMLInputElement>("model-field");
    expect(input.value).toBe("");
    expect(input.placeholder).toBe(H.reviews.visionPlaceholder);
    expect(screen.getByTestId("reviewer-model").textContent).toContain("accepts image input");
    expect(screen.getByTestId("reviewer-draft").textContent).toContain("configured local Ollama server");
    expect(screen.queryByTestId("key-field")).toBeNull();
    fireEvent.change(input, { target: { value: "   " } });
    fireEvent.blur(input);
    await wait();
    expect(settings_set).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: "  vision-local:7b  " } });
    fireEvent.keyDown(input, { key: "Enter" });
    await wait();
    expect(settings_set).toHaveBeenCalledTimes(1);
    expect(saved()).toMatchObject({ provider: { kind: "ollama", model: "vision-local:7b" }, fix_rounds: 0 });
    expect(screen.queryByTestId("reviewer-draft")).toBeNull();
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.localReceives);
    expect(screen.getByTestId("design-reviews-state").textContent).toBe(H.reviews.on);
    expect(screen.getByTestId("reviewer-about").textContent).not.toContain("key");
    fireEvent.click(screen.getByText(H.reviews.noDefault));
    await wait();
    expect(saved().provider).toBeNull();
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
  });

  it("keeps a previous cloud recipient visible until the Ollama model is saved", async () => {
    const { saved, settings_set } = await settingsWith({
      automatic: true, provider: { kind: "google", model: "cloud-reviewer" }, about: ["Previous provider price"], fix_rounds: 2,
    });
    fireEvent.click(screen.getByText(H.providers.ollama));
    await wait();
    expect(screen.queryByTestId("key-field")).toBeNull();
    expect(screen.getByTestId("reviewer-draft").textContent).toContain(H.reviews.stillActive("Google", "cloud-reviewer"));
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.receives("Google"));
    expect(settings_set).not.toHaveBeenCalled();
    const input = screen.getByTestId("model-field");
    fireEvent.change(input, { target: { value: "vision:latest" } });
    fireEvent.blur(input);
    await wait();
    expect(saved().provider).toEqual({ kind: "ollama", model: "vision:latest" });
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.localReceives);
    const details = screen.getByTestId("reviewer-about").textContent;
    expect(details).not.toContain(H.reviews.spends);
    expect(details).not.toContain("Previous provider price");
    expect(details).toContain(H.reviews.designerCost("Anthropic"));
  });

  it("retains an explicit Ollama reviewer across the off switch without enabling it in the background", async () => {
    const provider = { kind: "ollama", model: "local:vision" };
    const { saved, settings_set } = await settingsWith({ automatic: false, provider, fix_rounds: 0 });
    expect(screen.getByTestId("design-reviews-state").textContent).toBe(H.reviews.off);
    expect(screen.queryByTestId("reviewer-model")).toBeNull();
    expect(screen.queryByTestId("reviewer-about")).toBeNull();
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
    expect(settings_set).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("design-reviews-switch"));
    await wait();
    expect(saved()).toMatchObject({ automatic: true, provider });
    expect(screen.getByTestId("reviewer-receives").textContent).toBe(H.reviews.localReceives);
    expect(screen.getByTestId("reviewer-about").textContent).not.toContain("key");
    fireEvent.click(screen.getByTestId("design-reviews-switch"));
    await wait();
    expect(saved()).toMatchObject({ automatic: false, provider });
    expect(screen.queryByTestId("reviewer-receives")).toBeNull();
  });
});
