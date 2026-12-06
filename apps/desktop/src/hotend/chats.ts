// The chat the window shows in each project: the window's own view state, kept in its
// storage across restarts and never in the store. Showing a chat writes nothing in the
// core; the core's active chat changes only when a chat is made or used.
import type { Chat, ProjectDetail } from "@/lib/core";

import type { RunState } from "./run";
import { S } from "./strings";

const SHOWN_KEY = "hotend.chats";
const SHOWN_KEPT = 200;

function readShown(): Record<string, string> {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(SHOWN_KEY) ?? "{}");
    return typeof stored === "object" && stored !== null && !Array.isArray(stored) ? (stored as Record<string, string>) : {};
  } catch {
    return {};
  }
}

/** The chat last shown in the project, if the window remembers one. */
export function rememberedChat(projectId: string): string | null {
  const chatId = readShown()[projectId];
  return typeof chatId === "string" ? chatId : null;
}

export function rememberChat(projectId: string, chatId: string): void {
  try {
    const rest = Object.entries(readShown()).filter(([id]) => id !== projectId);
    const shown = Object.fromEntries([...rest, [projectId, chatId]].slice(-SHOWN_KEPT));
    window.localStorage.setItem(SHOWN_KEY, JSON.stringify(shown));
  } catch {
    // The project then opens on its active chat.
  }
}

/**
 * The current version of the shown chat: the one selector for it. Only Home's cards and
 * Settings read a project's own current version, which is its active chat's.
 */
export function currentOf(detail: Pick<ProjectDetail, "chat"> | null | undefined): number | null {
  return detail?.chat.current_version ?? null;
}

/** The chats a list shows, in the core's order: the archived ones only when asked for. */
export function listedChats(chats: readonly Chat[], showArchived: boolean): Chat[] {
  return chats.filter((chat) => showArchived || !chat.archived);
}

/** True while a run goes in another chat of the project than the one shown. */
export function runElsewhere(state: { run: RunState | null; project: Pick<ProjectDetail, "chat"> | null }): boolean {
  return state.run?.status === "running" && state.project !== null && state.run.chatId !== state.project.chat.id;
}

/**
 * Why the shown chat cannot be changed now, in the words the screen says, or null: it is
 * archived, or a run goes in another chat. A run in the chat itself has its own words.
 */
export function chatLock(state: { run: RunState | null; project: Pick<ProjectDetail, "chat"> | null }): string | null {
  if (state.project?.chat.archived) return S.chats.archivedLocked;
  return runElsewhere(state) ? S.chats.busy : null;
}

/** True when the version is on the shown chat's line: going back to it stays in the chat. */
export function onLine(detail: Pick<ProjectDetail, "line"> | null | undefined, version: number): boolean {
  return detail?.line.includes(version) ?? false;
}
