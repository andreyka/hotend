// The chat list at the head of the conversation column: one row per chat of the project,
// with its name (always drawn as text), the version it started from, a mark on the chat a
// run goes in, and a mark on a chat whose run ended while it was not shown. Choosing a row
// shows that chat; nothing is written.
import { ChevronDown, ChevronRight } from "lucide-react";
import { useId, useState } from "react";

import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";
import type { Chat } from "@/lib/core";
import { cn } from "@/lib/utils";

import { listedChats } from "./chats";
import { S } from "./strings";

export function ChatList({
  chats,
  shownId,
  workingId,
  unread,
  onShow,
}: {
  chats: readonly Chat[];
  /** The chat the conversation below shows. */
  shownId: string;
  /** The chat a run goes in, if one does. */
  workingId: string | null;
  /** Chats whose run ended while another chat was shown. */
  unread: readonly string[];
  onShow(chatId: string): void;
}) {
  const [open, setOpen] = useState(chats.length > 1);
  const [showArchived, setShowArchived] = useState(false);
  const switchId = useId();
  const shown = chats.find((chat) => chat.id === shownId) ?? null;
  // The shown chat stays in the list when it is archived.
  const listed = listedChats(chats, showArchived).concat(shown?.archived && !showArchived ? [shown] : []);
  const archived = chats.some((chat) => chat.archived);
  const marked = chats.some((chat) => chat.id !== shownId && (chat.id === workingId || unread.includes(chat.id)));

  return (
    <div className="border-b border-app-line px-2 py-1.5" data-testid="chat-list">
      <button
        type="button"
        className="app-ring flex h-7 w-full min-w-0 items-center gap-1.5 rounded-control px-2 text-left hover:bg-app-hover"
        aria-expanded={open}
        aria-label={open ? S.chats.fold : S.chats.unfold}
        onClick={() => {
          setOpen(!open);
        }}
      >
        {open ? (
          <ChevronDown className="size-3.5 shrink-0 text-app-text-2" strokeWidth={1.5} aria-hidden />
        ) : (
          <ChevronRight className="size-3.5 shrink-0 text-app-text-2" strokeWidth={1.5} aria-hidden />
        )}
        <span className="t-ui-strong shrink-0">{S.chats.label}</span>
        {!open && shown ? (
          <span className="t-ui min-w-0 truncate text-app-text-2" data-testid="chat-shown">
            {shown.name}
          </span>
        ) : null}
        {!open && marked ? <span className="ml-auto size-1.5 shrink-0 rounded-pill bg-app-accent-fill" aria-hidden /> : null}
      </button>
      {open ? (
        <div className="mt-1 space-y-1">
          <ul className="app-scroll max-h-48 space-y-0.5 overflow-y-auto" aria-label={S.chats.label}>
            {listed.map((chat) => {
              const isShown = chat.id === shownId;
              const working = chat.id === workingId;
              const fresh = !isShown && unread.includes(chat.id);
              return (
                <li key={chat.id}>
                  <button
                    type="button"
                    data-testid="chat-row"
                    data-chat={chat.id}
                    aria-current={isShown ? "true" : undefined}
                    className={cn(
                      "app-ring flex w-full min-w-0 items-center gap-2 rounded-control px-2 py-1 text-left hover:bg-app-hover",
                      isShown && "bg-app-subtle",
                    )}
                    onClick={() => {
                      if (!isShown) onShow(chat.id);
                    }}
                  >
                    <span className="min-w-0 flex-1">
                      <span className={cn("t-ui block truncate", chat.archived && "text-app-text-2")}>{chat.name}</span>
                      {chat.start_version !== null || chat.archived ? (
                        <span className="t-caption block truncate text-app-text-3">
                          {[chat.start_version !== null ? S.chats.fromVersion(chat.start_version) : null, chat.archived ? S.chats.archived : null]
                            .filter((part) => part !== null)
                            .join(" · ")}
                        </span>
                      ) : null}
                    </span>
                    {working ? (
                      <span role="img" aria-label={S.chats.working} title={S.chats.working} data-testid="chat-working" className="shrink-0">
                        <Spinner className="size-3.5" />
                      </span>
                    ) : fresh ? (
                      <span
                        role="img"
                        aria-label={S.chats.unread}
                        title={S.chats.unread}
                        data-testid="chat-unread"
                        className="size-2 shrink-0 rounded-pill bg-app-accent-fill"
                      />
                    ) : null}
                  </button>
                </li>
              );
            })}
          </ul>
          {archived ? (
            <div className="flex items-center gap-2 px-2 py-0.5">
              <Switch id={switchId} checked={showArchived} onCheckedChange={setShowArchived} />
              <label htmlFor={switchId} className="t-caption text-app-text-2">
                {S.chats.showArchived}
              </label>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
