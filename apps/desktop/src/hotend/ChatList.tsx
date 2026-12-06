// The chat list at the head of the conversation column: one row per chat of the project,
// with its name (always drawn as text), the version it started from, a mark on the chat a
// run goes in, and a mark on a chat whose run ended while it was not shown. Choosing a row
// shows that chat; nothing is written. Starting a chat, renaming and archiving come in as
// actions from the window: without them the list has no button for them.
import { ChevronDown, ChevronRight, Ellipsis, Plus } from "lucide-react";
import { useId, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Menu, MenuContent, MenuItem, MenuTrigger } from "@/components/ui/menu";
import { Select } from "@/components/ui/select";
import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";
import type { Chat } from "@/lib/core";
import { cn } from "@/lib/utils";

import { IconButton } from "./bits";
import { listedChats } from "./chats";
import { S } from "./strings";

/** What "New chat" needs: the versions to start from, and the one to preselect. */
export type NewChatOffer = {
  versions: readonly number[];
  /** The version being looked at, preselected. */
  preselect: number | null;
  /** While a run goes in the project: why a chat cannot be started now. */
  busy: string | null;
  onCreate(fromVersion: number, name: string | null): Promise<void> | void;
};

/** The words of a refusal the action threw, or a general sentence. */
function refusalOf(thrown: unknown): string {
  if (typeof thrown === "object" && thrown !== null && "message" in thrown && typeof thrown.message === "string") return thrown.message;
  return String(thrown);
}

/** "New chat": a version to start from, preselected, and an optional name. */
export function NewChatPicker({ offer }: { offer: NewChatOffer }) {
  const [open, setOpen] = useState(false);
  const [version, setVersion] = useState<string>("");
  const [name, setName] = useState("");
  const [working, setWorking] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const nameId = useId();
  const newest = [...offer.versions].sort((a, b) => b - a);
  const chosen = version !== "" ? version : String(offer.preselect ?? newest[0] ?? "");

  if (!open) {
    return (
      <div className="px-2 py-0.5">
        <Button
          variant="ghost"
          size="sm"
          className="gap-1.5 px-2"
          disabled={offer.busy !== null || newest.length === 0}
          onClick={() => {
            setVersion("");
            setName("");
            setRefusal(null);
            setOpen(true);
          }}
          data-testid="new-chat"
        >
          <Plus className="size-4" strokeWidth={1.5} />
          {S.chats.newChat}
        </Button>
        {offer.busy !== null ? (
          <p className="t-caption px-2 text-app-text-2" data-testid="new-chat-busy">
            {offer.busy}
          </p>
        ) : null}
      </div>
    );
  }
  const start = async () => {
    if (chosen === "" || offer.busy !== null) return;
    setWorking(true);
    setRefusal(null);
    try {
      await offer.onCreate(Number(chosen), name.trim() === "" ? null : name.trim());
      setOpen(false);
    } catch (thrown) {
      setRefusal(refusalOf(thrown));
    } finally {
      setWorking(false);
    }
  };
  return (
    <form
      className="space-y-2 rounded-card border border-app-line bg-app-raised p-2"
      data-testid="new-chat-picker"
      onSubmit={(event) => {
        event.preventDefault();
        void start();
      }}
    >
      <div className="flex items-center gap-2">
        <span className="t-caption shrink-0 text-app-text-2">{S.chats.startFrom}</span>
        <Select
          label={S.chats.startFrom}
          value={chosen}
          onChange={setVersion}
          options={newest.map((number) => ({ value: String(number), label: S.chats.startFromVersion(number) }))}
          className="min-w-24"
        />
      </div>
      <label htmlFor={nameId} className="t-caption block text-app-text-2">
        {S.chats.nameLabel}
      </label>
      <Input
        id={nameId}
        value={name}
        maxLength={80}
        onChange={(event) => {
          setName(event.target.value);
        }}
      />
      {offer.busy !== null ? <p className="t-caption text-app-text-2">{offer.busy}</p> : null}
      {refusal !== null ? (
        <p className="t-caption text-app-fail" data-testid="new-chat-refusal">
          {refusal}
        </p>
      ) : null}
      <div className="flex justify-end gap-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => {
            setOpen(false);
          }}
        >
          {S.chats.cancel}
        </Button>
        <Button type="submit" variant="outline" size="sm" disabled={working || offer.busy !== null || chosen === ""} data-testid="new-chat-start">
          {S.chats.start}
        </Button>
      </div>
    </form>
  );
}

function RenameForm({ chat, onRename, onDone }: { chat: Chat; onRename(chatId: string, name: string): Promise<void> | void; onDone(): void }) {
  const [name, setName] = useState(chat.name);
  const [refusal, setRefusal] = useState<string | null>(null);
  return (
    <form
      className="space-y-1 px-2 py-1"
      data-testid="rename-chat"
      onSubmit={(event) => {
        event.preventDefault();
        const wanted = name.trim();
        if (wanted === "" || wanted === chat.name) {
          onDone();
          return;
        }
        void Promise.resolve(onRename(chat.id, wanted)).then(onDone, (thrown: unknown) => {
          setRefusal(refusalOf(thrown));
        });
      }}
    >
      <Input
        aria-label={S.chats.renameLabel}
        value={name}
        maxLength={80}
        autoFocus
        onChange={(event) => {
          setName(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.stopPropagation();
            onDone();
          }
        }}
      />
      {refusal !== null ? <p className="t-caption text-app-fail">{refusal}</p> : null}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" size="xs" onClick={onDone}>
          {S.chats.cancel}
        </Button>
        <Button type="submit" variant="outline" size="xs">
          {S.chats.save}
        </Button>
      </div>
    </form>
  );
}

export function ChatList({
  chats,
  shownId,
  workingId,
  unread,
  onShow,
  newChat,
  onRename,
  onArchive,
}: {
  chats: readonly Chat[];
  /** The chat the conversation below shows. */
  shownId: string;
  /** The chat a run goes in, if one does. */
  workingId: string | null;
  /** Chats whose run ended while another chat was shown. */
  unread: readonly string[];
  onShow(chatId: string): void;
  newChat?: NewChatOffer;
  onRename?(chatId: string, name: string): Promise<void> | void;
  /** `archived` false brings the chat back. */
  onArchive?(chatId: string, archived: boolean): Promise<void> | void;
}) {
  const [open, setOpen] = useState(chats.length > 1);
  const [showArchived, setShowArchived] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const switchId = useId();
  const shown = chats.find((chat) => chat.id === shownId) ?? null;
  // The shown chat stays in the list when it is archived.
  const listed = listedChats(chats, showArchived).concat(shown?.archived && !showArchived ? [shown] : []);
  const archived = chats.some((chat) => chat.archived);
  const marked = chats.some((chat) => chat.id !== shownId && (chat.id === workingId || unread.includes(chat.id)));
  const hasMenu = onRename !== undefined || onArchive !== undefined;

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
              if (renaming === chat.id && onRename) {
                return (
                  <li key={chat.id}>
                    <RenameForm
                      chat={chat}
                      onRename={onRename}
                      onDone={() => {
                        setRenaming(null);
                      }}
                    />
                  </li>
                );
              }
              return (
                <li key={chat.id} className={cn("flex min-w-0 items-center gap-1 rounded-control", isShown && "bg-app-subtle")}>
                  <button
                    type="button"
                    data-testid="chat-row"
                    data-chat={chat.id}
                    aria-current={isShown ? "true" : undefined}
                    className="app-ring flex min-w-0 flex-1 items-center gap-2 rounded-control px-2 py-1 text-left hover:bg-app-hover"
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
                  {hasMenu ? (
                    <Menu>
                      <MenuTrigger
                        render={
                          <IconButton label={S.chats.actions(chat.name)} data-testid="chat-menu" className="shrink-0">
                            <Ellipsis strokeWidth={1.5} />
                          </IconButton>
                        }
                      />
                      <MenuContent align="end">
                        {onRename ? (
                          <MenuItem
                            onClick={() => {
                              setRenaming(chat.id);
                            }}
                          >
                            {S.chats.rename}
                          </MenuItem>
                        ) : null}
                        {onArchive ? (
                          <MenuItem onClick={() => void onArchive(chat.id, !chat.archived)}>
                            {chat.archived ? S.chats.bringBack : S.chats.archive}
                          </MenuItem>
                        ) : null}
                      </MenuContent>
                    </Menu>
                  ) : null}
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
          {newChat ? <NewChatPicker offer={newChat} /> : null}
        </div>
      ) : null}
    </div>
  );
}
