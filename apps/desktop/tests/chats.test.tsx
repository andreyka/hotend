// Chats in the window: the list at the head of the conversation, the shown chat as the
// window's own view state, a run's stream in its own chat only, and the one selector of the
// shown chat's current version.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import type { Chat, CoreClient, ProjectDetail, ShellEvent } from "@/lib/core";
import { ChatList } from "@/hotend/ChatList";
import { currentOf, rememberedChat } from "@/hotend/chats";
import { Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { createHotendStore, type HotendStore } from "@/hotend/store";

import { cableBoxClient, detail, PROJECT, settled } from "./cable-box";
import { standInPending } from "./fake-pending";

afterEach(cleanup);
beforeEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
});

const MAIN: Chat = { ...detail.chat, id: PROJECT, name: "Main", current_version: 2 };
const SIDE: Chat = { ...detail.chat, id: "side", name: "Taller box", start_version: 1, current_version: 1 };
const OLD: Chat = { ...detail.chat, id: "old", name: "First try", start_version: 1, current_version: 1, archived: true };

/** The cable box with three chats: the first one, active; one from version 1; one archived. */
function chatsClient(answers: Partial<CoreClient> = {}, chats: Chat[] = [SIDE, MAIN, OLD]) {
  const project_get = vi.fn((_project: string, chatId: string) => {
    const chat = chats.find((entry) => entry.id === chatId);
    if (!chat) return Promise.reject(new Error(`no chat ${chatId}`));
    const shown: ProjectDetail = {
      ...detail,
      chats,
      chat,
      line: chat.id === PROJECT ? [1, 2] : [1],
      transcript: chat.id === PROJECT ? detail.transcript : [],
    };
    return Promise.resolve(shown);
  });
  return cableBoxClient({ project_get, ...answers });
}

const runEvent = (chat_id: string, inner: Extract<ShellEvent, { channel: "run" }>["event"]): ShellEvent => ({
  channel: "run",
  run_id: "r1",
  project_id: PROJECT,
  chat_id,
  event: inner,
});
const said = (chat_id: string, text: string) => runEvent(chat_id, { kind: "agent", event: { type: "text_delta", text } as never });
const finished = (chat_id: string) => runEvent(chat_id, { kind: "finished", stop_reason: "done", error: null });

describe("the chat list", () => {
  const rows = () => screen.getAllByTestId("chat-row");
  const rowAt = (index: number): HTMLElement => {
    const found = rows()[index];
    if (!found) throw new Error(`no row ${index}`);
    return found;
  };

  it("names each chat as text, with the version it started from", () => {
    const odd: Chat = { ...SIDE, name: "<b>Taller</b> & wider" };
    render(<ChatList chats={[odd, MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} />);
    expect(rows().map((row) => row.dataset.chat)).toEqual(["side", PROJECT]);
    expect(screen.getByText("<b>Taller</b> & wider")).toBeTruthy();
    expect(document.querySelector("[data-testid=chat-list] b")).toBeNull();
    expect(within(rowAt(0)).getByText("from version 1")).toBeTruthy();
    // The first chat started from nothing.
    expect(within(rowAt(1)).queryByText(/from version/)).toBeNull();
    expect(rowAt(1).getAttribute("aria-current")).toBe("true");
  });

  it("marks the chat a run goes in, and one whose run ended while it was not shown", () => {
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId="side" unread={[]} onShow={() => undefined} />);
    expect(within(rowAt(0)).getByTestId("chat-working").getAttribute("aria-label")).toBe("Hotend is working in this chat");
    cleanup();
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId={null} unread={["side", PROJECT]} onShow={() => undefined} />);
    expect(within(rowAt(0)).getByTestId("chat-unread")).toBeTruthy();
    // The shown chat is never marked unread.
    expect(within(rowAt(1)).queryByTestId("chat-unread")).toBeNull();
  });

  it("shows a chat when its row is chosen, and does nothing for the shown one", () => {
    const onShow = vi.fn();
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={onShow} />);
    fireEvent.click(rowAt(1));
    expect(onShow).not.toHaveBeenCalled();
    fireEvent.click(rowAt(0));
    expect(onShow).toHaveBeenCalledWith("side");
  });

  it("hides archived chats behind a switch, except the one shown", () => {
    render(<ChatList chats={[SIDE, MAIN, OLD]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} />);
    expect(rows().map((row) => row.dataset.chat)).toEqual(["side", PROJECT]);
    fireEvent.click(screen.getByRole("switch"));
    expect(rows().map((row) => row.dataset.chat)).toEqual(["side", PROJECT, "old"]);
    expect(within(rowAt(2)).getByText("from version 1 · Archived")).toBeTruthy();
    cleanup();
    render(<ChatList chats={[SIDE, MAIN, OLD]} shownId="old" workingId={null} unread={[]} onShow={() => undefined} />);
    expect(rows().map((row) => row.dataset.chat)).toEqual(["side", PROJECT, "old"]);
  });

  it("folds, and starts folded on the shown chat's name when there is one chat", () => {
    render(<ChatList chats={[MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} />);
    expect(screen.queryAllByTestId("chat-row")).toEqual([]);
    expect(screen.getByTestId("chat-shown").textContent).toBe("Main");
    fireEvent.click(screen.getByRole("button", { name: "Show the chats" }));
    expect(rows()).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Hide the chats" }));
    expect(screen.queryAllByTestId("chat-row")).toEqual([]);
  });
});

describe("the shown chat", () => {
  it("opens on the active chat, and on the one shown last while it is there and not archived", async () => {
    const store = createHotendStore(chatsClient());
    await store.getState().openProject(PROJECT);
    expect(store.getState().project?.chat.id).toBe(PROJECT);

    window.localStorage.setItem("hotend.chats", JSON.stringify({ [PROJECT]: "side" }));
    const again = createHotendStore(chatsClient());
    await again.getState().openProject(PROJECT);
    expect(again.getState().project?.chat.id).toBe("side");
    expect(currentOf(again.getState().project)).toBe(1);

    // Archived since, or gone: the active chat, which the window then remembers.
    for (const remembered of ["old", "gone"]) {
      window.localStorage.setItem("hotend.chats", JSON.stringify({ [PROJECT]: remembered }));
      const later = createHotendStore(chatsClient());
      await later.getState().openProject(PROJECT);
      expect(later.getState().project?.chat.id).toBe(PROJECT);
      expect(rememberedChat(PROJECT)).toBe(PROJECT);
    }
  });

  it("is shown by reading alone, and kept in the window's storage", async () => {
    const client = chatsClient();
    const store = createHotendStore(client);
    await store.getState().openProject(PROJECT);
    expect(currentOf(store.getState().project)).toBe(2);
    const calls = (name: string) => (client as unknown as Record<string, { mock?: { calls: unknown[] } }>)[name]?.mock?.calls.length ?? 0;
    const names = Object.keys(client).filter((name) => (client as unknown as Record<string, { mock?: unknown }>)[name]?.mock !== undefined);
    const before = Object.fromEntries(names.map((name) => [name, calls(name)]));

    await store.getState().showChat("side");
    await settled();

    const called = names.filter((name) => calls(name) > (before[name] ?? 0));
    const reads = ["project_get", "version_get", "version_mesh", "preparation_get", "slice_get", "print_jobs"];
    expect(called.filter((name) => !reads.includes(name))).toEqual([]);
    expect(client.project_get).toHaveBeenLastCalledWith(PROJECT, "side");
    expect(store.getState().project?.chat.id).toBe("side");
    expect(currentOf(store.getState().project)).toBe(1);
    expect(rememberedChat(PROJECT)).toBe("side");
    // The core's active chat did not change: the project still names the first one.
    expect(store.getState().project?.project.active_chat).toBe(PROJECT);
  });

  it("takes no late reading of the chat shown before", async () => {
    let answerMain: (() => void) | null = null;
    const base = chatsClient();
    const read = base.project_get;
    let held = false;
    base.project_get = vi.fn(async (project: string, chat: string) => {
      const shown = await read(project, chat);
      if (held && chat === PROJECT) await new Promise<void>((resolve) => (answerMain = resolve));
      return shown;
    });
    const store = createHotendStore(base);
    await store.getState().openProject(PROJECT);
    held = true;
    // A run event reads the open project again; the maker shows another chat meanwhile.
    store.getState().receive(said(PROJECT, "Working."));
    store.getState().receive(finished(PROJECT));
    await store.getState().showChat("side");
    (answerMain as (() => void) | null)?.();
    await settled();
    expect(store.getState().project?.chat.id).toBe("side");
  });
});

describe("a run in one chat of the project", () => {
  async function open(client: CoreClient): Promise<HotendStore> {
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
  const row = (chatId: string) => document.querySelector(`[data-testid=chat-row][data-chat="${chatId}"]`) as HTMLElement;

  it("streams in that chat only, and marks it unread when it ends while another is shown", async () => {
    const message_send = vi.fn().mockResolvedValue({ run_id: "r1", chat_id: PROJECT });
    const store = await open(chatsClient({ message_send }));
    await act(async () => {
      await store.getState().sendMessage("Make it taller.");
      store.getState().receive(said(PROJECT, "Making it taller."));
      await settled();
    });
    expect(message_send).toHaveBeenCalledWith(PROJECT, PROJECT, "Make it taller.", null);
    expect(store.getState().run?.chatId).toBe(PROJECT);
    expect(screen.getByTestId("live-run").textContent).toContain("Making it taller.");

    await act(async () => {
      await store.getState().showChat("side");
      await settled();
    });
    // The other chat shows neither the stream nor the message; the list marks the running chat.
    expect(screen.queryByTestId("live-run")).toBeNull();
    expect(screen.queryByText("Make it taller.")).toBeNull();
    expect(within(row(PROJECT)).getByTestId("chat-working")).toBeTruthy();

    await act(async () => {
      store.getState().receive(finished(PROJECT));
      await settled();
      await settled();
    });
    // Nothing switches by itself: the run's chat is marked until it is shown.
    expect(store.getState().project?.chat.id).toBe("side");
    expect(store.getState().unread[PROJECT]).toEqual([PROJECT]);
    expect(within(row(PROJECT)).getByTestId("chat-unread")).toBeTruthy();

    await act(async () => {
      await store.getState().showChat(PROJECT);
      await settled();
    });
    expect(store.getState().unread[PROJECT]).toBeUndefined();
    expect(within(row(PROJECT)).queryByTestId("chat-unread")).toBeNull();
  });

  it("is taken up after a reload in the chat it was sent in", async () => {
    window.sessionStorage.setItem("hotend.live", JSON.stringify({ [PROJECT]: "r9" }));
    window.sessionStorage.setItem("hotend.live.chats", JSON.stringify({ [PROJECT]: "side" }));
    const asked = { id: 99, run_id: "r9", role: "user" as const, text: "Rounder corners.", at_ms: Date.now(), remembered: true };
    const base = chatsClient();
    const read = base.project_get;
    base.project_get = vi.fn(async (project: string, chat: string) => {
      const shown = await read(project, chat);
      return chat === "side" ? { ...shown, transcript: [asked] } : shown;
    });
    const store = createHotendStore(base);
    await store.getState().openProject(PROJECT);
    // The first chat is shown; the run is the side chat's.
    expect(store.getState().project?.chat.id).toBe(PROJECT);
    expect(store.getState().run).toMatchObject({ runId: "r9", chatId: "side", resumed: true });
  });
});

describe("the current version", () => {
  it("is read through the one selector, except on Home's cards and in Settings", () => {
    const root = join(import.meta.dirname, "..", "src");
    const files: string[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir)) {
        const path = join(dir, name);
        if (statSync(path).isDirectory()) walk(path);
        else if (/\.(ts|tsx)$/.test(name)) files.push(path);
      }
    };
    walk(root);
    const readers = files
      .map((path) => ({ file: relative(root, path).replaceAll("\\", "/"), text: readFileSync(path, "utf-8") }))
      .filter(({ text }) => text.includes("current_version"))
      .map(({ file, text }) => {
        if (file !== "hotend/store.ts") return file;
        // The store reads a project's own current version for its Home card only.
        const card = text.slice(text.indexOf("const readCard = "), text.indexOf("};", text.indexOf("const readCard = ")));
        return text.split("current_version").length - 1 === card.split("current_version").length - 1 ? null : file;
      })
      .filter((file) => file !== null)
      .sort();
    expect(readers).toEqual(["host/Settings.tsx", "hotend/Home.tsx", "hotend/chats.ts", "lib/core/bindings.ts"]);
    // The selector reads the shown chat.
    expect(readFileSync(join(root, "hotend/chats.ts"), "utf-8").match(/current_version/g)).toHaveLength(1);
  });
});
