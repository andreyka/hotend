// Chats in the window, the second part: the busy and archived states, the versions rail on
// the shown chat's line, and the actions that come in from the window (New chat, the row
// menu, Bring back, New chat from a version), tested on stand-ins.
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useEffect, type ReactNode } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import type { Chat, CoreClient } from "@/lib/core";
import type { Snapshot } from "@/lib/core/pending";
import { ChatList, NewChatPicker, type NewChatOffer } from "@/hotend/ChatList";
import { ArchivedLine, Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { SnapshotsPanel } from "@/hotend/Snapshots";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { VersionRail } from "@/hotend/VersionRail";

import { PROJECT, settled } from "./cable-box";
import { chatsClient, MAIN, OLD, said, SIDE } from "./chats-client";
import { fakeClient } from "./fake-client";
import { standInPending } from "./fake-pending";

afterEach(cleanup);
beforeEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
});

/** Renders `view` once the project is open, in the chat the window remembers. */
async function open(client: CoreClient, view: () => ReactNode, shown: string = PROJECT): Promise<HotendStore> {
  window.localStorage.setItem("hotend.chats", JSON.stringify({ [PROJECT]: shown }));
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
        <PendingContext value={standInPending({ snapshots_list: vi.fn().mockResolvedValue([]) })}>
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

const box = () => document.getElementById("hotend-composer") as HTMLTextAreaElement | null;

describe("a chat while another chat's run goes", () => {
  it("has its message box off, with the busy sentence, and no stop button", async () => {
    const message_send = vi.fn().mockResolvedValue({ run_id: "r1", chat_id: PROJECT });
    const store = await open(chatsClient({ message_send }), () => <Conversation projectId={PROJECT} />);
    await act(async () => {
      await store.getState().sendMessage("Make it taller.");
      store.getState().receive(said(PROJECT, "Making it taller."));
      await settled();
    });
    // In the running chat the run can be stopped, and nothing says the chat is busy.
    expect(screen.getByTestId("stop-run")).toBeTruthy();
    expect(screen.queryByTestId("chat-busy")).toBeNull();

    await act(async () => {
      await store.getState().showChat("side");
      await settled();
    });
    expect(box()?.disabled).toBe(true);
    expect(screen.getByTestId("chat-busy").textContent).toBe(S.chats.busy);
    expect(screen.queryByTestId("stop-run")).toBeNull();
  });
});

describe("an archived chat", () => {
  it("remembered, is not opened on: the project opens on its active chat", async () => {
    await open(chatsClient(), () => <Conversation projectId={PROJECT} />, OLD.id);
    expect(document.querySelector("[data-testid=chat-row][aria-current=true]")?.getAttribute("data-chat")).toBe(PROJECT);
    expect(box()).not.toBeNull();
  });

  it("shown, has no message box: one line, with Bring back when the window gives it", async () => {
    const store = await open(chatsClient(), () => <Conversation projectId={PROJECT} />);
    await act(async () => {
      await store.getState().showChat(OLD.id);
      await settled();
    });
    expect(store.getState().project?.chat.id).toBe(OLD.id);
    expect(box()).toBeNull();
    expect(screen.getByTestId("archived-line").textContent).toContain(S.chats.archivedLine);
    // Not granted to the window yet: no button.
    expect(screen.queryByTestId("bring-back")).toBeNull();

    cleanup();
    const onBringBack = vi.fn();
    render(<ArchivedLine onBringBack={onBringBack} />);
    fireEvent.click(screen.getByTestId("bring-back"));
    expect(onBringBack).toHaveBeenCalledOnce();
  });
});

describe("New chat", () => {
  const offer = (over: Partial<NewChatOffer> = {}): NewChatOffer => ({
    versions: [1, 2, 3],
    preselect: 2,
    busy: null,
    onCreate: vi.fn(),
    ...over,
  });

  it("preselects the version being looked at, and starts from it with the name given", async () => {
    const given = offer();
    render(<NewChatPicker offer={given} />);
    fireEvent.click(screen.getByTestId("new-chat"));
    expect(screen.getByRole("combobox", { name: S.chats.startFrom }).textContent).toContain("v2");
    fireEvent.change(screen.getByLabelText(S.chats.nameLabel), { target: { value: "  Rounder  " } });
    await act(async () => {
      fireEvent.click(screen.getByTestId("new-chat-start"));
      await settled();
    });
    expect(given.onCreate).toHaveBeenCalledWith(2, "Rounder");
    expect(screen.queryByTestId("new-chat-picker")).toBeNull();
  });

  it("without a name lets Hotend name it, and shows the core's refusal", async () => {
    const given = offer({ onCreate: vi.fn().mockRejectedValue({ kind: "invalid_input", message: "No version 9.", next_step: "" }) });
    render(<NewChatPicker offer={given} />);
    fireEvent.click(screen.getByTestId("new-chat"));
    await act(async () => {
      fireEvent.click(screen.getByTestId("new-chat-start"));
      await settled();
    });
    expect(given.onCreate).toHaveBeenCalledWith(2, null);
    expect(screen.getByTestId("new-chat-refusal").textContent).toBe("No version 9.");
  });

  it("is off while a run goes in the project, and says why", () => {
    render(<NewChatPicker offer={offer({ busy: S.chats.busy })} />);
    expect((screen.getByTestId("new-chat") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("new-chat-busy").textContent).toBe(S.chats.busy);
  });

  it("has no button in the list unless the window gives the action", () => {
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} />);
    expect(screen.queryByTestId("new-chat")).toBeNull();
    expect(screen.queryByTestId("chat-menu")).toBeNull();
    cleanup();
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} newChat={offer()} />);
    expect(screen.getByTestId("new-chat")).toBeTruthy();
  });
});

describe("the row menu", () => {
  const menuOf = async (chatId: string) => {
    const row = document.querySelector(`[data-testid=chat-row][data-chat="${chatId}"]`)?.parentElement as HTMLElement;
    await act(async () => {
      fireEvent.click(within(row).getByTestId("chat-menu"));
      await settled();
    });
  };

  it("renames a chat with the name typed", async () => {
    const onRename = vi.fn();
    render(<ChatList chats={[SIDE, MAIN]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} onRename={onRename} />);
    await menuOf("side");
    await act(async () => {
      fireEvent.click(await screen.findByRole("menuitem", { name: S.chats.rename }));
      await settled();
    });
    fireEvent.change(screen.getByLabelText(S.chats.renameLabel), { target: { value: "Taller, rounder" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: S.chats.save }));
      await settled();
    });
    expect(onRename).toHaveBeenCalledWith("side", "Taller, rounder");
    expect(screen.queryByTestId("rename-chat")).toBeNull();
  });

  it("archives a chat, and brings an archived one back", async () => {
    const onArchive = vi.fn();
    render(<ChatList chats={[SIDE, MAIN, OLD]} shownId={PROJECT} workingId={null} unread={[]} onShow={() => undefined} onArchive={onArchive} />);
    await menuOf("side");
    await act(async () => {
      fireEvent.click(await screen.findByRole("menuitem", { name: S.chats.archive }));
      await settled();
    });
    expect(onArchive).toHaveBeenLastCalledWith("side", true);
    fireEvent.click(screen.getByRole("switch"));
    await menuOf("old");
    await act(async () => {
      fireEvent.click(await screen.findByRole("menuitem", { name: S.chats.bringBack }));
      await settled();
    });
    expect(onArchive).toHaveBeenLastCalledWith("old", false);
  });
});

describe("the versions rail", () => {
  const dots = () => screen.getAllByRole("button").filter((button) => button.dataset.dot !== undefined).map((button) => Number(button.dataset.dot));

  it("shows the shown chat's line, and every version on the switch", async () => {
    await open(chatsClient(), () => <VersionRail stage="design" projectId={PROJECT} />, "side");
    expect(dots()).toEqual([1]);
    fireEvent.click(screen.getByTestId("rail-all"));
    expect(dots()).toEqual([1, 2]);
    expect(screen.getByTestId("dot-2").dataset.offLine).toBe("true");
    expect(screen.getByTestId("dot-2").getAttribute("aria-label")).toContain(S.rail.otherChat);
    fireEvent.click(screen.getByTestId("rail-all"));
    expect(dots()).toEqual([1]);
  });

  it("compares a feature edit with its parent in 3D without changing the current version", async () => {
    const store = await open(chatsClient(), () => <VersionRail stage="design" projectId={PROJECT} />);
    const project = store.getState().project;
    if (!project) throw new Error("Project did not open");
    act(() => store.setState({ project: {
      ...project,
      versions: project.versions.map((v) => v.number === 2 ? { ...v, origin: "edit_features", note: "Edited lid and clip" } : v),
    } }));
    fireEvent.mouseEnter(screen.getByTestId("dot-2"));
    const card = screen.getByTestId("version-card");
    expect(card.textContent).toContain("Feature edit");
    expect(card.textContent).toContain("Edited lid and clip");
    const before = within(card).getByRole("button", { name: "Before · v1" });
    const after = within(card).getByRole("button", { name: "After · v2" });
    await act(async () => { fireEvent.click(before); await settled(); });
    expect(store.getState().look).toBe(1);
    expect(before.getAttribute("aria-pressed")).toBe("true");
    expect(store.getState().project?.chat.current_version).toBe(2);
    await act(async () => { fireEvent.click(after); await settled(); });
    expect(store.getState().look).toBeNull();
    expect(after.getAttribute("aria-pressed")).toBe("true");
  });

  it("has no switch when the line holds every version", async () => {
    await open(chatsClient(), () => <VersionRail stage="design" projectId={PROJECT} />);
    expect(dots()).toEqual([1, 2]);
    expect(screen.queryByTestId("rail-all")).toBeNull();
  });

  it("lets a version off the line be looked at, and offers a new chat from it in place of going back", async () => {
    const onNewChatFrom = vi.fn();
    const store = await open(chatsClient(), () => <VersionRail stage="design" projectId={PROJECT} onNewChatFrom={onNewChatFrom} />, "side");
    fireEvent.click(screen.getByTestId("rail-all"));
    fireEvent.mouseEnter(screen.getByTestId("dot-2"));
    const card = screen.getByTestId("version-card");
    expect(within(card).queryByTestId("use-version")).toBeNull();
    expect(within(card).getByTestId("look-at")).toBeTruthy();
    fireEvent.click(within(card).getByTestId("new-chat-from"));
    expect(onNewChatFrom).toHaveBeenCalledWith(2);
    await act(async () => {
      await store.getState().lookAt(2);
      await settled();
    });
    expect(store.getState().look).toBe(2);
  });

  it("without the action, says the version is not in the chat's versions", async () => {
    await open(chatsClient(), () => <VersionRail stage="design" projectId={PROJECT} />, "side");
    fireEvent.click(screen.getByTestId("rail-all"));
    fireEvent.mouseEnter(screen.getByTestId("dot-2"));
    const card = screen.getByTestId("version-card");
    expect(within(card).queryByTestId("use-version")).toBeNull();
    expect(within(card).getByTestId("off-line").textContent).toBe(S.chats.offLine);
  });
});

describe("a snapshot of a version off the line", () => {
  const snap = (name: string, version: number): Snapshot => ({
    id: name,
    project_id: PROJECT,
    name,
    version,
    note: "",
    created_at_ms: Date.now() - 60_000,
    printed_job_id: null,
    printed_sha256: null,
  });

  async function show(onNewChatFrom?: (version: number) => void, locked: string | null = null) {
    const pending = standInPending({ snapshots_list: vi.fn().mockResolvedValue([snap("Short", 2), snap("First", 1)]) });
    render(
      <CoreContext value={fakeClient({})}>
        <PendingContext value={pending}>
          <SnapshotsPanel projectId={PROJECT} chatId="side" current={3} line={[1, 3]} locked={locked} onRestored={() => undefined} onNewChatFrom={onNewChatFrom} />
        </PendingContext>
      </CoreContext>,
    );
    await act(async () => {
      await settled();
    });
  }
  const rowOf = (name: string) => document.querySelector(`[data-testid=snapshot-row][data-name="${name}"]`) as HTMLElement;

  it("is not restored: a new chat from its version is offered when the window can", async () => {
    const onNewChatFrom = vi.fn();
    await show(onNewChatFrom);
    expect(within(rowOf("Short")).queryByTestId("snapshot-restore")).toBeNull();
    fireEvent.click(within(rowOf("Short")).getByTestId("snapshot-new-chat"));
    expect(onNewChatFrom).toHaveBeenCalledWith(2);
    // A snapshot on the line is restored as before.
    expect(within(rowOf("First")).getByTestId("snapshot-restore")).toBeTruthy();
  });

  it("says why without the action, and restoring says why the chat cannot change", async () => {
    await show(undefined, S.chats.busy);
    expect(within(rowOf("Short")).getByTestId("snapshot-off-line").textContent).toBe(S.chats.offLine);
    expect((within(rowOf("First")).getByTestId("snapshot-restore") as HTMLButtonElement).disabled).toBe(true);
    expect(within(rowOf("First")).getByTestId("snapshot-locked").textContent).toBe(S.chats.busy);
  });
});

describe("the window's chat actions, through the calls on the stand-in", () => {
  /** The conversation and the rail with the actions wired as the studio wires them. */
  function Wired() {
    const createChat = useHotend((state) => state.createChat);
    const renameChat = useHotend((state) => state.renameChat);
    const archiveChat = useHotend((state) => state.archiveChat);
    const newChatFrom = useHotend((state) => state.newChatFrom);
    return (
      <>
        <Conversation
          projectId={PROJECT}
          chatActions={{ onCreate: createChat, onRename: renameChat, onArchive: archiveChat }}
          onBringBack={(chatId) => void archiveChat(chatId, false)}
        />
        <VersionRail stage="design" projectId={PROJECT} onNewChatFrom={(version) => void newChatFrom(version)} />
      </>
    );
  }

  /** A stand-in whose chats change with chat_create, chat_rename and chat_archive. */
  function changingChats() {
    const chats: Chat[] = [SIDE, MAIN, OLD];
    /** Changes a chat the stand-in holds; a chat it does not hold fails the test. */
    const update = (chatId: string, change: Partial<Chat>): Promise<Chat> => {
      const index = chats.findIndex((chat) => chat.id === chatId);
      const old = chats[index];
      if (old === undefined) throw new Error(`the stand-in holds no chat ${chatId}`);
      const next: Chat = { ...old, ...change };
      chats[index] = next;
      return Promise.resolve(next);
    };
    const chat_create = vi.fn((_project: string, from: number, name: string | null) => {
      const made: Chat = {
        ...SIDE,
        id: `c${chats.length}`,
        name: name ?? `From version ${from}`,
        auto_name: name === null,
        start_version: from,
        current_version: from,
        archived: false,
      };
      chats.push(made);
      return Promise.resolve(made);
    });
    const chat_rename = vi.fn((_project: string, chatId: string, name: string) =>
      update(chatId, { name, auto_name: false }),
    );
    const chat_archive = vi.fn((_project: string, chatId: string, archived: boolean) => update(chatId, { archived }));
    return { chats, chat_create, chat_rename, chat_archive, client: chatsClient({ chat_create, chat_rename, chat_archive }, chats) };
  }

  const rowOf = (chatId: string) => document.querySelector(`[data-testid=chat-row][data-chat="${chatId}"]`)?.parentElement as HTMLElement;
  const menu = async (chatId: string, item: string) => {
    await act(async () => {
      fireEvent.click(within(rowOf(chatId)).getByTestId("chat-menu"));
      await settled();
    });
    await act(async () => {
      fireEvent.click(await screen.findByRole("menuitem", { name: item }));
      await settled();
    });
  };

  it("starts a chat from a version, renames it, archives it and brings it back", async () => {
    const stand = changingChats();
    const store = await open(stand.client, () => <Wired />, "side");

    // From the rail: a version off the shown chat's line starts a chat, which is shown.
    fireEvent.click(screen.getByTestId("rail-all"));
    fireEvent.mouseEnter(screen.getByTestId("dot-2"));
    await act(async () => {
      fireEvent.click(within(screen.getByTestId("version-card")).getByTestId("new-chat-from"));
      await settled();
      await settled();
    });
    expect(stand.chat_create).toHaveBeenLastCalledWith(PROJECT, 2, null);
    expect(store.getState().project?.chat.id).toBe("c3");
    expect(JSON.parse(window.localStorage.getItem("hotend.chats") ?? "{}")[PROJECT]).toBe("c3");

    // From the list: New chat with a name.
    fireEvent.click(screen.getByTestId("new-chat"));
    fireEvent.change(screen.getByLabelText(S.chats.nameLabel), { target: { value: "Lid" } });
    await act(async () => {
      fireEvent.click(screen.getByTestId("new-chat-start"));
      await settled();
      await settled();
    });
    expect(stand.chat_create).toHaveBeenCalledTimes(2);
    expect(stand.chat_create.mock.lastCall?.[2]).toBe("Lid");
    expect(store.getState().project?.chat.id).toBe("c4");
    expect(within(rowOf("c4")).getByText("Lid")).toBeTruthy();

    // Rename.
    await menu("c4", S.chats.rename);
    fireEvent.change(screen.getByLabelText(S.chats.renameLabel), { target: { value: "Lid, thinner" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: S.chats.save }));
      await settled();
      await settled();
    });
    expect(stand.chat_rename).toHaveBeenCalledWith(PROJECT, "c4", "Lid, thinner");
    expect(within(rowOf("c4")).getByText("Lid, thinner")).toBeTruthy();

    // Archive the shown chat: it stays shown, read only, with Bring back.
    await menu("c4", S.chats.archive);
    expect(stand.chat_archive).toHaveBeenLastCalledWith(PROJECT, "c4", true);
    expect(store.getState().project?.chat.archived).toBe(true);
    expect(box()).toBeNull();
    expect(screen.getByTestId("archived-line")).toBeTruthy();

    // Bring back from the archived line.
    await act(async () => {
      fireEvent.click(screen.getByTestId("bring-back"));
      await settled();
      await settled();
    });
    expect(stand.chat_archive).toHaveBeenLastCalledWith(PROJECT, "c4", false);
    expect(store.getState().project?.chat.archived).toBe(false);
    expect(box()).not.toBeNull();
    expect(store.getState().error).toBeNull();
  });

  it("shows the core's refusal of a new chat from the rail as the window's error", async () => {
    const chat_create = vi.fn().mockRejectedValue({ kind: "chat_busy", message: "A message is in progress.", next_step: "" });
    const store = await open(chatsClient({ chat_create }), () => <Wired />, "side");
    fireEvent.click(screen.getByTestId("rail-all"));
    fireEvent.mouseEnter(screen.getByTestId("dot-2"));
    await act(async () => {
      fireEvent.click(within(screen.getByTestId("version-card")).getByTestId("new-chat-from"));
      await settled();
    });
    expect(store.getState().error?.message).toBe("A message is in progress.");
    expect(store.getState().project?.chat.id).toBe("side");
  });
});
