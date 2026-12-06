// Chats for the window's tests: the cable box with three chats, and run events of a chat.
import { vi } from "vitest";

import type { Chat, CoreClient, ProjectDetail, ShellEvent } from "@/lib/core";

import { cableBoxClient, detail, PROJECT } from "./cable-box";

export const MAIN: Chat = { ...detail.chat, id: PROJECT, name: "Main", current_version: 2 };
export const SIDE: Chat = { ...detail.chat, id: "side", name: "Taller box", start_version: 1, current_version: 1 };
export const OLD: Chat = { ...detail.chat, id: "old", name: "First try", start_version: 1, current_version: 1, archived: true };

/** The cable box with three chats: the first one, active; one from version 1; one archived. */
export function chatsClient(answers: Partial<CoreClient> = {}, chats: Chat[] = [SIDE, MAIN, OLD]) {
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

export const runEvent = (chat_id: string, inner: Extract<ShellEvent, { channel: "run" }>["event"]): ShellEvent => ({
  channel: "run",
  run_id: "r1",
  project_id: PROJECT,
  chat_id,
  event: inner,
});
export const said = (chat_id: string, text: string) => runEvent(chat_id, { kind: "agent", event: { type: "text_delta", text } as never });
export const finished = (chat_id: string) => runEvent(chat_id, { kind: "finished", stop_reason: "done", error: null });
