// A refused fix proposal stays in the offer: the long message Hotend wrote never lands in the
// chat's message box, and the chat shows no error card of its own. A typed message that is
// refused still comes back into the box, as before.
import { act, cleanup, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import type { ApiError } from "@/lib/core";
import { Conversation } from "@/hotend/Conversation";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import type { HotendStore } from "@/hotend/store";

import { cableBoxClient, PROJECT, settled } from "./cable-box";
import { standInPending } from "./fake-pending";

afterEach(cleanup);

const REFUSAL: ApiError = {
  kind: "busy",
  message: "This project is already working on a message.",
  next_step: "Wait for it to finish.",
};
const FIX = { report_id: "o1", message: "My print did not come out right. Please propose ONE change for the report below.", measure_first: false, asked: 0 };

async function open(message_send: ReturnType<typeof vi.fn>): Promise<HotendStore> {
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
      <CoreContext value={cableBoxClient({ message_send: message_send as never })}>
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

const box = () => document.getElementById("hotend-composer") as HTMLTextAreaElement;

describe("a refused fix proposal", () => {
  it("leaves the message box empty and the chat without an error card", async () => {
    const message_send = vi.fn().mockRejectedValue(REFUSAL);
    const store = await open(message_send);
    let refused: unknown = null;
    await act(async () => {
      await store.getState().askFix(FIX).catch((error: unknown) => {
        refused = error;
      });
      await settled();
    });
    expect(message_send).toHaveBeenCalledWith(PROJECT, PROJECT, FIX.message, "o1", null);
    expect(refused).toEqual(REFUSAL);
    expect(box().value).toBe("");
    expect(screen.queryByTestId("send-again")).toBeNull();
    expect(store.getState().sendError).toBeNull();
    expect(store.getState().lastMessage).toBeNull();
    expect(store.getState().sent).toBeNull();
  });

  it("is unlike a typed message, which comes back into the box with the chat's card", async () => {
    const store = await open(vi.fn().mockRejectedValue(REFUSAL));
    await act(async () => {
      await store.getState().sendMessage("Make it taller");
      await settled();
    });
    expect(box().value).toBe("Make it taller");
    expect(screen.getByTestId("send-again")).toBeTruthy();
  });

  it("once sent, is the message a failed run sends again", async () => {
    const store = await open(vi.fn().mockResolvedValue({ run_id: "r1" }));
    await act(async () => {
      await store.getState().askFix(FIX);
      await settled();
    });
    expect(store.getState().lastMessage).toBe(FIX.message);
    expect(box().value).toBe("");
  });
});
