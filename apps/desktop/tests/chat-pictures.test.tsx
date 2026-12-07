// Pictures with a message (PROTOCOL 8.2, "Pictures in a chat"): added to the shown chat's
// next message from the system's picker (the page never names a file) or with Use in chat on
// a report's picture, after Hotend's own dialog; shown as a strip of previews over the message
// box, each removable; sent with the next typed message, each in its own form, and only after
// the person agreed in Hotend's own dialog that pictures go to the chosen provider; the
// agreement withdrawn in the settings. Every picture here is invented.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import { ChatPictures } from "@/host/Settings";
import { pictureConsents } from "@/host/store";
import { H } from "@/host/strings";
import type { Attachment, ProviderKind, Settings } from "@/lib/core";
import type { PendingCommands } from "@/lib/core/pending";
import { Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { ReportPictures } from "@/hotend/inspector/PrintReport";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";

import { cableBoxClient, PROJECT, settled } from "./cable-box";
import { standInPending } from "./fake-pending";

afterEach(cleanup);

const picture = (n: number, waiting = true): Attachment => ({
  sha256: String(n).repeat(64).slice(0, 64),
  kind: "picture",
  width: 1568,
  height: 1176,
  fine_width: 2576,
  fine_height: 1932,
  name: `lid ${n}.jpg`,
  animated: false,
  detail: n === 2 ? "fine" : "normal",
  added_at_ms: n,
  waiting,
  sent: !waiting,
  preview_png_base64: `cHJldmlldw${n}`,
});

const SETTINGS = {
  provider: { kind: "anthropic" as const, model: "scripted" },
  printer_id: "bambu-x2d",
  material: { id: "pla-basic", family: "PLA" },
  max_turns: 24,
  slicer_executables: {},
  plate_type: null,
  nozzle_diameter_mm: null,
  spool: { slot: "1", colour: null, silk: false },
} as unknown as Settings;

type Opened = {
  store: HotendStore;
  client: ReturnType<typeof cableBoxClient>;
  agree: (provider: ProviderKind) => void;
};

/** The project open on its first chat, whose pictures are `start`; the provider is
 *  Anthropic, agreed to when `agreed`. */
async function open(start: Attachment[], { agreed = false, pending = {} as Partial<PendingCommands> } = {}): Promise<Opened> {
  let kept = [...start];
  let settings: Settings = agreed ? { ...SETTINGS, pictures: { consents: [{ provider: "anthropic", at_ms: 1 }] } } : SETTINGS;
  const client = cableBoxClient({
    settings_get: vi.fn(() => Promise.resolve(settings)),
    provider_key_status: vi.fn(() => Promise.resolve(true)),
    chat_attachment_list: vi.fn(() => Promise.resolve(kept)),
    chat_attachment_add: vi.fn(() => {
      kept = [...kept, picture(kept.length + 1)];
      return Promise.resolve(kept);
    }),
    chat_attachment_remove: vi.fn((_project: string, _chat: string, sha256: string) => {
      kept = kept.filter((one) => one.sha256 !== sha256);
      return Promise.resolve(kept);
    }),
    message_send: vi.fn(() => {
      kept = kept.map((one) => (one.waiting ? { ...one, waiting: false, sent: true } : one));
      return Promise.resolve({ run_id: "r1" });
    }),
  } as never);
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
        <PendingContext value={standInPending(pending)}>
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
  return {
    store,
    client,
    agree: (provider) => {
      settings = { ...SETTINGS, pictures: { consents: [{ provider, at_ms: 2 }] } };
    },
  };
}

const box = () => document.getElementById("hotend-composer") as HTMLTextAreaElement;

async function type(text: string) {
  await act(async () => {
    fireEvent.change(box(), { target: { value: text } });
    fireEvent.keyDown(box(), { key: "Enter" });
    await settled();
  });
}

describe("pictures with a message", () => {
  it("shows the waiting pictures of the chat over the message box, not the sent ones", async () => {
    const { client } = await open([picture(1, false), picture(2), picture(3)]);
    expect(client.chat_attachment_list).toHaveBeenCalledWith(PROJECT, PROJECT);
    const strip = screen.getByTestId("message-pictures");
    expect(strip.querySelectorAll("li")).toHaveLength(2);
    const first = screen.getByAltText(S.talk.pictures.alt(1));
    expect(first.getAttribute("src")).toBe("data:image/png;base64,cHJldmlldw2");
    expect(first.getAttribute("title")).toBe("lid 2.jpg");
  });

  it("adds one from the system's picker, naming the chat only, and takes one off", async () => {
    const { client } = await open([]);
    expect(screen.queryByTestId("message-pictures")).toBeNull();
    await act(async () => {
      fireEvent.click(screen.getByTestId("message-picture-add"));
      await settled();
    });
    expect(client.chat_attachment_add).toHaveBeenCalledWith(PROJECT, PROJECT, null);
    expect(screen.getByTestId("message-picture-1")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByLabelText(S.talk.pictures.removeOne(1)));
      await settled();
    });
    expect(client.chat_attachment_remove).toHaveBeenCalledWith(PROJECT, PROJECT, picture(1).sha256);
    expect(screen.queryByTestId("message-pictures")).toBeNull();
  });

  it("changes nothing when the picker is cancelled and shows a refusal in the core's words", async () => {
    const { client } = await open([picture(1)]);
    vi.mocked(client.chat_attachment_add).mockResolvedValueOnce(null);
    await act(async () => {
      fireEvent.click(screen.getByTestId("message-picture-add"));
      await settled();
    });
    expect(screen.getByTestId("message-pictures").querySelectorAll("li")).toHaveLength(1);
    expect(screen.queryByTestId("message-pictures-note")).toBeNull();
    vi.mocked(client.chat_attachment_add).mockRejectedValueOnce({
      kind: "invalid_input",
      message: "a chat holds at most 4 pictures waiting to be sent",
      next_step: null,
    });
    await act(async () => {
      fireEvent.click(screen.getByTestId("message-picture-add"));
      await settled();
    });
    expect(screen.getByTestId("message-pictures-note").textContent).toBe("a chat holds at most 4 pictures waiting to be sent");
  });

  it("sends the waiting pictures, each in its own form, once the provider is agreed to", async () => {
    const { client } = await open([picture(1, false), picture(2), picture(3)], { agreed: true });
    await type("Is the lid corner lifting?");
    expect(client.message_send).toHaveBeenCalledWith(PROJECT, PROJECT, "Is the lid corner lifting?", null, [
      { sha256: picture(2).sha256, detail: "fine" },
      { sha256: picture(3).sha256, detail: "normal" },
    ]);
    // The pictures that went no longer wait.
    expect(screen.queryByTestId("message-pictures")).toBeNull();
  });

  it("sends no pictures with a message when none wait", async () => {
    const { client } = await open([picture(1, false)]);
    await type("Make it taller");
    expect(client.message_send).toHaveBeenCalledWith(PROJECT, PROJECT, "Make it taller", null, null);
  });

  it("asks in Hotend's own dialog before the first picture goes, and keeps the message when not agreed", async () => {
    const attachment_consent_ask = vi.fn(() => Promise.resolve({ agreed: false }));
    const { client } = await open([picture(1)], { pending: { attachment_consent_ask } });
    await type("Is this warped?");
    expect(attachment_consent_ask).toHaveBeenCalledWith("anthropic");
    expect(client.message_send).not.toHaveBeenCalled();
    expect(box().value).toBe("Is this warped?");
    expect(screen.getByTestId("message-pictures-note").textContent).toBe(S.talk.pictures.notAgreed);
    expect(screen.getByTestId("message-pictures").querySelectorAll("li")).toHaveLength(1);
  });

  it("sends the message with its pictures once the person agreed there", async () => {
    let agree: (provider: ProviderKind) => void = () => undefined;
    const attachment_consent_ask = vi.fn((provider: ProviderKind) => {
      // The shell records the agreement; the settings read again say so.
      agree(provider);
      return Promise.resolve({ agreed: true });
    });
    const opened = await open([picture(1)], { pending: { attachment_consent_ask } });
    agree = opened.agree;
    await type("Is this warped?");
    expect(attachment_consent_ask).toHaveBeenCalledTimes(1);
    expect(opened.client.message_send).toHaveBeenCalledWith(PROJECT, PROJECT, "Is this warped?", null, [
      { sha256: picture(1).sha256, detail: "normal" },
    ]);
    expect(box().value).toBe("");
    expect(screen.queryByTestId("message-pictures-note")).toBeNull();
  });

  it("leaves the waiting pictures for the next typed message when a fix proposal is sent", async () => {
    const { store, client } = await open([picture(1)], { agreed: true });
    await act(async () => {
      await store.getState().askFix({ report_id: "o1", message: "Please propose ONE change.", measure_first: false, asked: 0 });
      await settled();
    });
    expect(client.message_send).toHaveBeenCalledWith(PROJECT, PROJECT, "Please propose ONE change.", "o1", null);
  });
});

describe("Use in chat on a report's picture", () => {
  const person = (n: number) => ({
    sha256: String(n).repeat(64).slice(0, 64),
    width: 1568,
    height: 1045,
    name: `photo ${n}.jpg`,
    added_at_ms: n,
    preview_png_base64: `cHJldmlldw${n}`,
  });
  const acts = (toChat: (reportId: string, sha256: string) => Promise<boolean>) => ({
    list: vi.fn(() => Promise.resolve([person(1), person(2)])),
    add: vi.fn(() => Promise.resolve(null)),
    remove: vi.fn(() => Promise.resolve([])),
    toChat: vi.fn(toChat),
  });

  it("names the report and the picture, and says when it was added", async () => {
    const actions = acts(() => Promise.resolve(true));
    render(<ReportPictures reportId="rep-1" {...actions} editable={false} />);
    await act(async () => {
      await settled();
    });
    await act(async () => {
      fireEvent.click(screen.getByLabelText(S.print.pictures.useOneInChat(2)));
      await settled();
    });
    expect(actions.toChat).toHaveBeenCalledWith("rep-1", person(2).sha256);
    expect(screen.getByTestId("pictures-in-chat").textContent).toBe(S.print.pictures.inChat);
  });

  it("says nothing when the person did not confirm, and shows a refusal in the core's words", async () => {
    const actions = acts(() => Promise.resolve(false));
    render(<ReportPictures reportId="rep-1" {...actions} editable />);
    await act(async () => {
      await settled();
    });
    await act(async () => {
      fireEvent.click(screen.getByTestId("picture-chat-1"));
      await settled();
    });
    expect(screen.queryByTestId("pictures-in-chat")).toBeNull();
    actions.toChat.mockRejectedValueOnce({ kind: "invalid_input", message: "That picture is no longer with its report: add it to the chat from its file.", next_step: null });
    await act(async () => {
      fireEvent.click(screen.getByTestId("picture-chat-1"));
      await settled();
    });
    expect(screen.getByTestId("pictures-refused").textContent).toBe("That picture is no longer with its report: add it to the chat from its file.");
  });

  it("is not offered without the command", async () => {
    const { toChat, ...rest } = acts(() => Promise.resolve(true));
    void toChat;
    render(<ReportPictures reportId="rep-1" {...rest} editable />);
    await act(async () => {
      await settled();
    });
    expect(screen.queryByTestId("picture-chat-1")).toBeNull();
  });

  it("adds through the store to the shown chat of the open project", async () => {
    const { store, client } = await open([]);
    let added = false;
    await act(async () => {
      added = await store.getState().pictureToChat("rep-1", person(1).sha256);
      await settled();
    });
    expect(added).toBe(true);
    expect(client.chat_attachment_add).toHaveBeenCalledWith(PROJECT, PROJECT, { report_id: "rep-1", sha256: person(1).sha256 });
    expect(screen.getByTestId("message-picture-1")).toBeTruthy();
  });
});

describe("the agreement in the settings", () => {
  async function shown(consents: unknown[], attachment_consent_withdraw = vi.fn<(provider: ProviderKind) => Promise<null>>(() => Promise.resolve(null))) {
    let settings = { ...SETTINGS, pictures: { consents } } as unknown as Settings;
    const settings_get = vi.fn(() => Promise.resolve(settings));
    const withdraw = vi.fn((provider: ProviderKind) => {
      settings = { ...SETTINGS, pictures: { consents: [] } } as unknown as Settings;
      return attachment_consent_withdraw(provider);
    });
    render(
      <MemoryRouter>
        <CoreContext value={cableBoxClient({ settings_get, provider_key_status: vi.fn(() => Promise.resolve(true)) } as never)}>
          <PendingContext value={standInPending({ attachment_consent_withdraw: withdraw })}>
            <HostProvider>
              <ChatPictures />
            </HostProvider>
          </PendingContext>
        </CoreContext>
      </MemoryRouter>,
    );
    await act(async () => {
      await settled();
    });
    return { settings_get, withdraw };
  }

  it("says Hotend asks first when nothing is agreed", async () => {
    await shown([]);
    expect(screen.getByTestId("chat-pictures-state").textContent).toBe(H.pictures.none);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("names the provider agreed to, and withdraws it there", async () => {
    const { settings_get, withdraw } = await shown([{ provider: "google", at_ms: 1_700_000_000_000 }]);
    expect(screen.getByTestId("chat-pictures-google").textContent).toContain("Pictures you attach go to Google");
    const reads = settings_get.mock.calls.length;
    await act(async () => {
      fireEvent.click(screen.getByTestId("chat-pictures-withdraw-google"));
      await settled();
    });
    expect(withdraw).toHaveBeenCalledWith("google");
    expect(settings_get.mock.calls.length).toBeGreaterThan(reads);
    expect(screen.getByTestId("chat-pictures-state").textContent).toBe(H.pictures.none);
  });
});

describe("the agreement as the settings hold it", () => {
  it("reads each provider and when, and nothing that is not one", () => {
    expect(pictureConsents(null)).toEqual([]);
    expect(pictureConsents(SETTINGS)).toEqual([]);
    const held = { ...SETTINGS, pictures: { consents: [{ provider: "google", at_ms: 5 }, { provider: 3 }, null, "x"] } } as unknown as Settings;
    expect(pictureConsents(held)).toEqual([{ provider: "google", at_ms: 5 }]);
    expect(pictureConsents({ ...SETTINGS, pictures: [] } as unknown as Settings)).toEqual([]);
  });
});
