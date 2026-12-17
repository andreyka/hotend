// The conversation column (DESIGN_SPEC 4.3.1, 4.3.5, 6.4): the stored text, a marker per
// version, the streaming run with its one work line, and the composer. No bubbles, no
// typewriter effect, no raw tool output: the AI's work is shown as work on the part.
import { ArrowUp, ChevronDown, ChevronRight, ImagePlus, Square, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router";

import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { Tooltip } from "@/components/ui/tooltip";
import { useHost, usePending } from "@/host/core-context";
import { canTalk, pictureConsents } from "@/host/store";
import { H } from "@/host/strings";
import { toApiError, type ApiError, type EngineResult, type ProjectDetail, type ProvenGuess, type TranscriptEntry, type Version } from "@/lib/core";
import type { ResearchNeeded } from "@/lib/core/agent-events";
import { cn } from "@/lib/utils";

import { ErrorCard, StatusIcon } from "./bits";
import { ChatList } from "./ChatList";
import { chatLock, currentOf, cycleOf } from "./chats";
import { useHotend } from "./context";
import { cycleLine, doubtLines, isAnswer, isMessage, NOTE, REVIEWER } from "./cycle";
import { plainLine, sentence } from "./format";
import { refusalText } from "./inspector/PrintReport";
import { Markdown } from "./markdown";
import { proofOf, statusLine } from "./proof";
import {
  finishedSteps,
  proposedPrint,
  messageLimitReason,
  providerFailure,
  rememberedRun,
  runCaption,
  runSegments,
  runTokens,
  textSegments,
  workLine,
  type RunMemory,
  type RunSegment,
  type RunState,
} from "./run";
import { versionOf } from "./store";
import { S } from "./strings";
import { useStudioUi } from "./ui";
import { markerLines, versionLabel } from "./versions";

type Item =
  | { type: "entry"; entry: TranscriptEntry; segments: RunSegment[] | null; steps: string[]; research?: ResearchNeeded }
  | { type: "version"; version: Version }
  | { type: "stopped"; key: string; at: number | null }
  | { type: "answer-cut"; key: string };

function AnswerCut() {
  return (
    <p className="t-ui mt-2 text-app-text" role="status" data-testid="answer-cut">
      {S.talk.answerCut}
    </p>
  );
}

/**
 * The stored conversation in the order it was lived. A version the maker made (a changed
 * size, the example) sits where it was made. The versions of one of Hotend's runs sit
 * inside that run's text where they arrived, as they did while it streamed, when this
 * window remembers the run (`remember`, see run.ts); otherwise they are listed before the
 * text, so that the column still ends with what Hotend said last. A run the maker
 * stopped ends with a line that says so. The entries and versions of the run that is on
 * screen are left out; the live section draws them.
 */
export function storedItems(
  detail: ProjectDetail,
  liveRunId: string | null,
  liveVersions: ReadonlySet<number>,
  remember: (runId: string) => (Pick<RunMemory, "status" | "marks"> & Partial<RunMemory>) | null = rememberedRun,
): Item[] {
  const entries = detail.transcript.filter((entry) => !(isAnswer(entry) && entry.run_id === liveRunId));
  const versions = detail.versions.filter((version) => !liveVersions.has(version.number));
  const items: Item[] = [];
  let next = 0;
  const takeVersionsBefore = (atMs: number): Version[] => {
    const taken: Version[] = [];
    while (next < versions.length && (versions[next]?.created_at_ms ?? 0) < atMs) {
      const version = versions[next++];
      if (version) taken.push(version);
    }
    return taken;
  };
  entries.forEach((entry, index) => {
    const made = takeVersionsBefore(entry.at_ms);
    const memory = remember(entry.run_id);
    if (!isAnswer(entry)) {
      for (const version of made) items.push({ type: "version", version });
      items.push({ type: "entry", entry, segments: null, steps: [] });
    } else {
      // The versions of this run, at the place in its text where each one arrived.
      const marks = (memory?.marks ?? []).filter((mark) => made.some((version) => version.number === mark.version));
      const marked = new Set(marks.map((mark) => mark.version));
      for (const version of made) if (!marked.has(version.number)) items.push({ type: "version", version });
      items.push({
        type: "entry",
        entry,
        segments: marks.length > 0 ? textSegments(entry.text, marks) : null,
        // The steps as they were written while the run streamed: the same lines, the same count.
        steps: memory?.steps ?? [],
        // The last line of the run offers web research, when the run asked for it.
        ...(memory?.research && entries[index + 1]?.run_id !== entry.run_id ? { research: memory.research } : {}),
      });
    }
    const last = entries[index + 1]?.run_id !== entry.run_id;
    if (last && memory?.answerCut && entry.run_id !== liveRunId) {
      items.push({ type: "answer-cut", key: entry.run_id });
    }
    if (last && memory?.status === "cancelled" && entry.run_id !== liveRunId) {
      for (const version of takeVersionsBefore(entries[index + 1]?.at_ms ?? Number.POSITIVE_INFINITY).filter(
        (version) => version.origin !== "set_parameter" && memory.marks.some((mark) => mark.version === version.number),
      )) {
        items.push({ type: "version", version });
      }
      const before = detail.versions.filter((version) => version.created_at_ms <= (entries[index + 1]?.at_ms ?? Number.POSITIVE_INFINITY));
      items.push({ type: "stopped", key: entry.run_id, at: before.at(-1)?.number ?? null });
    }
  });
  for (const version of takeVersionsBefore(Number.POSITIVE_INFINITY)) items.push({ type: "version", version });
  return items;
}

function Speaker({ children }: { children: ReactNode }) {
  return <p className="t-caption mb-1 text-app-text-3">{children}</p>;
}

/** The reviewer's message to the designer: its doubts, and on demand all that was sent. */
function ToDesigner({ text }: { text: string }) {
  const doubts = doubtLines(text);
  return (
    <div data-testid="review-message">
      <Speaker>{S.review.toDesigner}</Speaker>
      <div className="t-ui space-y-1 rounded-card border border-app-line px-3 py-2 break-words text-app-text">
        {doubts.length > 0 ? (
          <ol className="list-decimal space-y-1 pl-5">
            {doubts.map((doubt, index) => (
              <li key={index}>{doubt}</li>
            ))}
          </ol>
        ) : null}
        <details>
          <summary className="t-caption app-ring w-fit cursor-pointer rounded-tag text-app-text-2">{S.review.whole}</summary>
          <p className="t-caption pt-1 whitespace-pre-wrap text-app-text-2">{text}</p>
        </details>
      </div>
    </div>
  );
}

/** What Hotend says of a cycle. Plain text: it quotes another model. */
function ReviewNote({ text }: { text: string }) {
  return (
    <div data-testid="review-note">
      <Speaker>{S.review.speaker}</Speaker>
      <p className="t-ui rounded-card border border-app-line px-3 py-2 break-words whitespace-pre-wrap text-app-text">{text}</p>
    </div>
  );
}

function VersionMarker({
  version,
  detail,
  results,
  provenOf,
  onStage,
  onLook,
}: {
  version: Version;
  detail: ProjectDetail;
  results: Record<number, EngineResult>;
  /** The store's `proven`: the guesses of each version a report of a print proves. */
  provenOf: Record<number, ProvenGuess[]>;
  onStage: boolean;
  onLook(): void;
}) {
  const parent = versionOf(detail, version.parent);
  const result = results[version.number];
  const proven = provenOf[version.number] ?? [];
  const lines = markerLines(
    parent ? { version: parent, result: results[parent.number] } : null,
    { version, result, proven },
  );
  const first = !parent && result ? statusLine(proofOf(result, proven)) : null;
  return (
    <button
      type="button"
      onClick={onLook}
      aria-label={S.marker.look(version.number)}
      data-testid={`marker-${version.number}`}
      className="group block w-full rounded-control py-1 text-left"
    >
      <span className="flex items-center gap-2">
        <span className={cn("h-px w-3 bg-app-line", onStage && "bg-app-accent")} />
        <span className={cn("t-caption font-medium text-app-text-2 group-hover:text-app-text", onStage && "text-app-accent")}>
          {versionLabel(version, parent, result)}
        </span>
        <span className="h-px flex-1 bg-app-line" />
      </span>
      {version.origin !== "set_parameter" && version.note ? (
        <span className="t-caption mt-1 block pl-5 text-app-text-2">“{version.note}”</span>
      ) : null}
      {lines.map((line, index) => (
        <span key={index} className="t-caption mt-0.5 flex items-start gap-1.5 pl-5 text-app-text-2">
          {first && index === 0 ? (
            <StatusIcon
              kind={first.kind === "problems" ? "problem" : first.kind === "measure" ? "question" : first.kind === "notes" ? "note" : "ok"}
              className="size-3.5"
            />
          ) : null}
          <span>{line}</span>
        </span>
      ))}
    </button>
  );
}

/** "Show steps (5)" and the lines behind it: one count, the count of the lines. */
function Steps({ steps, caption = false, title }: { steps: readonly { id: string; text: string }[]; caption?: boolean; title?: string }) {
  const [open, setOpen] = useState(false);
  if (steps.length === 0) return null;
  return (
    <>
      <button
        type="button"
        aria-expanded={open}
        title={title}
        data-testid={caption ? "run-caption" : "show-steps"}
        onClick={() => {
          setOpen(!open);
        }}
        className="t-caption -ml-1 inline-flex h-7 items-center gap-1 rounded-control px-1 text-app-text-3 hover:text-app-text"
      >
        {open ? <ChevronDown className="size-3.5" strokeWidth={1.5} /> : <ChevronRight className="size-3.5" strokeWidth={1.5} />}
        {open ? S.talk.hideSteps(steps.length) : S.talk.showSteps(steps.length)}
      </button>
      {open ? (
        <ol className="t-caption space-y-1 pb-1 pl-5 text-app-text-2" data-testid="steps">
          {steps.map((step) => (
            <li key={step.id}>{step.text}</li>
          ))}
        </ol>
      ) : null}
    </>
  );
}

/**
 * What to offer next to an answer whose run would have looked something up without web
 * research, from the agent's `research_needed` marker (kept in the run or its memory):
 * - not agreed yet (or the core did not say why): "Turn on web research", which asks for the
 *   agreement in the shell's own dialog for the chosen source, as Settings does;
 * - no source chosen, switched off for the project, a key needed, the provider refusing or
 *   having no research: the reason and a button to Settings, AI model, Web research;
 * - the project's allowance used up: the reason alone.
 * It says research is on only when the person agreed in that dialog, now or since the
 * answer. What keeps it from being turned on is said beside the button, with a second
 * button to the settings: the page is never left without a reason.
 */
export function researchOffer(need: ResearchNeeded): { kind: "consent" | "settings" | "none"; reason: string | null } {
  const reasons = S.talk.research.reasons;
  switch (need.state) {
    case null:
    case "needs_consent":
      return { kind: "consent", reason: null };
    case "off":
      return { kind: "settings", reason: need.source === "off" ? reasons.noSource : reasons.off };
    case "needs_key":
    case "provider_refused":
    case "unsupported_provider":
      return { kind: "settings", reason: reasons[need.state] };
    case "budget_used":
    case "stopped":
      return { kind: "none", reason: reasons.budget };
    default:
      return { kind: "settings", reason: null };
  }
}

export function ResearchAction({ need }: { need: ResearchNeeded }) {
  const pending = usePending();
  const navigate = useNavigate();
  const location = useLocation();
  const [state, setState] = useState<"idle" | "busy" | "asking" | "on" | "declined" | "problem">("idle");
  const [problem, setProblem] = useState("");
  const offer = researchOffer(need);
  const lookup = need.lookup;
  const toSettings = () => {
    void navigate("/settings/ai", { state: { from: location.pathname, focus: "web-research" } });
  };
  const stuck = (why: string) => {
    setProblem(why);
    setState("problem");
  };
  const turnOn = async () => {
    setState("busy");
    try {
      const options = await pending.research_source_options();
      const chosen = options.find((option) => option.chosen) ?? null;
      if (chosen === null || chosen.source === "off") {
        stuck(S.talk.research.reasons.noSource);
      } else if (!chosen.available) {
        stuck(chosen.reason ? sentence(plainLine(chosen.reason, 300)) : S.talk.research.reasons.unusable);
      } else if (chosen.agreed) {
        // Agreed since this answer: there is nothing to ask.
        setState("on");
      } else {
        setState("asking");
        const answer = await pending.research_consent_ask(chosen.source);
        setState(answer.agreed ? "on" : "declined");
      }
    } catch (thrown) {
      const error = toApiError(thrown);
      stuck([error.message, error.next_step].filter(Boolean).map((text) => sentence(plainLine(text, 300))).join(" "));
    }
  };
  if (offer.kind !== "consent") {
    return (
      <div className="mt-2 flex flex-wrap items-center gap-2" data-testid="research-action" data-kind={offer.kind}>
        {offer.kind === "settings" ? (
          <Button variant="outline" size="sm" onClick={toSettings} data-testid="research-settings-here">
            {need.state === "off" && need.source === "off" ? S.talk.research.chooseSource : S.talk.research.settings}
          </Button>
        ) : null}
        <span className="t-caption text-app-text-2">{[offer.reason, S.talk.research.why(lookup)].filter(Boolean).join(" ")}</span>
      </div>
    );
  }
  return (
    <div className="mt-2 flex flex-wrap items-center gap-2" data-testid="research-action" data-kind="consent" data-state={state}>
      {state === "on" ? null : (
        <Button variant="outline" size="sm" disabled={state === "busy" || state === "asking"} onClick={() => void turnOn()} data-testid="research-turn-on-here">
          {S.talk.research.turnOn}
        </Button>
      )}
      {state === "problem" ? (
        <Button variant="outline" size="sm" onClick={toSettings} data-testid="research-settings-here">
          {S.talk.research.settings}
        </Button>
      ) : null}
      <span className="t-caption text-app-text-2" role={state === "idle" || state === "busy" ? undefined : "status"}>
        {state === "on"
          ? S.talk.research.on
          : state === "declined"
            ? S.talk.research.declined
            : state === "problem"
              ? problem
              : state === "asking"
                ? S.talk.research.asking
                : S.talk.research.why(lookup)}
      </span>
    </div>
  );
}

function WorkLine({ run }: { run: RunState }) {
  const steps = finishedSteps(run);
  const running = run.status === "running";
  const caption = runCaption(run);
  return (
    <div className="mt-2">
      {running ? (
        <div className="flex min-h-7 items-start gap-2 py-1" data-testid="work-line">
          <Spinner className="mt-px size-3.5 text-app-text-2" />
          <span className="t-caption text-app-text-2">{workLine(run)}</span>
        </div>
      ) : caption !== null ? (
        <p className="t-caption py-1 text-app-text-3" data-testid="run-caption" title={runTokens(run) ?? undefined}>
          {caption}
        </p>
      ) : null}
      {/* One number for the work of a run: the lines of the disclosure, counted. */}
      <Steps steps={steps} caption={!running} title={runTokens(run) ?? undefined} />
    </div>
  );
}

function RunError({
  run,
  sendErrorKind,
  onRetry,
}: {
  run: RunState | null;
  sendErrorKind: boolean;
  onRetry(text?: string): void;
}) {
  const navigate = useNavigate();
  const sendError = useHotend((state) => state.sendError);
  const cancelRun = useHotend((state) => state.cancelRun);
  const current = useHotend((state) => currentOf(state.project));
  const settings = useHost((state) => state.settings);
  const provider = settings?.provider ? H.providers[settings.provider.kind] : "your provider";
  const code = sendErrorKind && sendError ? ("code" in sendError ? sendError.code : sendError.kind) : (run?.error?.code ?? null);
  const message = sendErrorKind && sendError ? sendError.message : (run?.error?.message ?? "");

  // The message itself can always be sent again from the card: nothing typed is lost.
  const again = (
    <Button variant="outline" size="sm" onClick={() => { onRetry(); }} data-testid="send-again">
      {S.runError.sendAgain}
    </Button>
  );
  const pair = (first: ReactNode) => (
    <span className="flex flex-wrap gap-2">
      {first}
      {again}
    </span>
  );
  const settingsButton = (
    <Button variant="outline" size="sm" onClick={() => void navigate("/settings/ai")}>
      {S.runError.openSettings}
    </Button>
  );
  const retry = (
    <Button variant="outline" size="sm" onClick={() => { onRetry(); }}>
      {S.runError.tryAgain}
    </Button>
  );
  const proceed = (
    <Button variant="outline" size="sm" onClick={() => { onRetry(S.runError.continueText); }}>
      {S.runError.continue}
    </Button>
  );

  // The part as the run left it: "unchanged" is not true of a run that made versions.
  const left = run && run.marks.length > 0 && current !== null ? S.runError.partAt(current) : S.runError.unchanged;

  const reason = messageLimitReason(message);
  if (reason) return <ErrorCard title={S.runError.messageLimit} nextStep={reason} action={settingsButton} code="message_limit" />;
  if (run?.status === "budget" && !sendErrorKind) {
    return <ErrorCard title={S.runError.budget(settings?.max_turns ?? 24, current)} action={proceed} code="budget" />;
  }
  switch (code) {
    case "no_credential":
    case "not_configured":
      return <ErrorCard title={S.runError.noKey(provider)} action={pair(settingsButton)} code={code} />;
    case "busy":
      return (
        <ErrorCard
          title={S.runError.busy}
          code={code}
          action={pair(
            <Button variant="outline" size="sm" onClick={() => void cancelRun()}>
              {S.runError.stopIt}
            </Button>,
          )}
        />
      );
    case "cap_exceeded":
    case "timeout":
      return <ErrorCard title={S.runError.limit(current)} action={proceed} code={code} />;
    case "too_many_refusals":
      return <ErrorCard title={S.runError.refusals} action={retry} code={code} />;
    case "sandbox_unavailable":
      return (
        <ErrorCard
          title={S.runError.sandbox}
          code={code}
          action={pair(
            <Button variant="outline" size="sm" onClick={() => void navigate("/settings/computer")}>
              {S.runError.openComputer}
            </Button>,
          )}
        />
      );
    default: {
      // What the provider answered, said in the window's words with the one thing to do;
      // the provider's own text is for a bug report and stays behind "Details".
      const raw = message.length > 600 ? `${message.slice(0, 599).trimEnd()}…` : message;
      const failure = providerFailure(code, message);
      if (failure !== null) {
        return (
          <ErrorCard
            title={S.runError.provider[failure](provider, settings?.provider?.model ?? null)}
            nextStep={left}
            action={failure === "key_rejected" || failure === "model_not_found" ? settingsButton : again}
            code={code}
            raw={raw}
            data-failure={failure}
          />
        );
      }
      return <ErrorCard title={S.runError.other} nextStep={left} action={retry} code={code} raw={raw} />;
    }
  }
}

function Composer({ empty, disabledReason }: { empty: boolean; disabledReason: ReactNode }) {
  const sendMessage = useHotend((state) => state.sendMessage);
  const cancelRun = useHotend((state) => state.cancelRun);
  const stopCycle = useHotend((state) => state.stopCycle);
  // The reviewer's cycle in the shown chat: the box stays open for typing, and sending asks
  // first whether to stop it.
  const cycle = useHotend((state) => {
    const going = cycleOf(state);
    return going !== null && going.chatId === state.project?.chat.id ? going : null;
  });
  const [asks, setAsks] = useState(false);
  const noReview = useHotend((state) => {
    const said = state.project ? state.noReview[state.project.project.id] : undefined;
    return said !== undefined && said.chatId === state.project?.chat.id ? said.line : null;
  });
  // The run of the shown chat: another chat's run is stopped in its own chat.
  const run = useHotend((state) => (state.run?.chatId === state.project?.chat.id ? state.run : null));
  const look = useHotend((state) => state.look);
  const current = useHotend((state) => currentOf(state.project));
  const sent = useHotend((state) => state.sent);
  const sendError = useHotend((state) => state.sendError);
  const lastMessage = useHotend((state) => state.lastMessage);
  const draft = useStudioUi((state) => state.draft);
  const [text, setText] = useState("");
  const field = useRef<HTMLTextAreaElement>(null);
  const running = run?.status === "running" && cycle === null;
  const disabled = disabledReason !== null;
  if (asks && cycle === null) setAsks(false);

  // The pictures waiting for the next message of the shown chat, added from the system's
  // picker (the page never names a file) or with Use in chat on a report's picture.
  const projectId = useHotend((state) => state.project?.project.id);
  const chatId = useHotend((state) => state.project?.chat.id);
  const chatPictures = useHotend((state) => state.chatPictures);
  const loadChatPictures = useHotend((state) => state.loadChatPictures);
  const attachPicture = useHotend((state) => state.attachPicture);
  const detachPicture = useHotend((state) => state.detachPicture);
  const settings = useHost((state) => state.settings);
  const refreshHost = useHost((state) => state.refresh);
  const pending = usePending();
  const [pictureBusy, setPictureBusy] = useState(false);
  const [pictureNote, setPictureNote] = useState<string | null>(null);
  const waiting =
    chatPictures !== null && chatPictures.projectId === projectId && chatPictures.chatId === chatId
      ? chatPictures.list.filter((one) => one.waiting)
      : [];
  useEffect(() => {
    if (projectId === undefined || chatId === undefined) return;
    // A chat whose pictures cannot be read shows none; adding one says why.
    loadChatPictures().catch(() => undefined);
  }, [projectId, chatId, loadChatPictures]);
  const pictureAct = (call: () => Promise<void>) => {
    setPictureBusy(true);
    setPictureNote(null);
    call()
      .catch((error: unknown) => {
        setPictureNote(refusalText(error));
      })
      .finally(() => {
        setPictureBusy(false);
      });
  };

  // Grows from one line to eight (40 px when empty).
  useLayoutEffect(() => {
    const area = field.current;
    if (!area) return;
    area.style.height = "auto";
    // An empty box is as high as its placeholder, which the browser measures (field-sizing)
    // and scrollHeight does not: with large text the placeholder takes two lines.
    area.style.height = area.value === "" ? "" : `${Math.min(area.scrollHeight + 2, 8 * 21 + 18)}px`;
  }, [text, running]);

  // Text the window puts in for the maker to finish (a picked face, a measurement).
  const taken = useRef(0);
  useEffect(() => {
    if (!draft || draft.tick === taken.current) return;
    taken.current = draft.tick;
    setText((before) => (before.trim() === "" ? draft.text : `${before.trimEnd()} ${draft.text}`));
    requestAnimationFrame(() => {
      const area = field.current;
      if (!area) return;
      area.focus();
      area.setSelectionRange(area.value.length, area.value.length);
    });
  }, [draft]);

  // A message the core refused to start was not sent: the box takes it back. One that is
  // sent again from a card leaves the box when it goes.
  const [seenError, setSeenError] = useState<ApiError | null>(null);
  if (sendError !== seenError) {
    setSeenError(sendError);
    if (sendError !== null && lastMessage !== null && text.trim() === "") setText(lastMessage);
  }
  const [seenSent, setSeenSent] = useState<string | null>(null);
  if (sent !== seenSent) {
    setSeenSent(sent);
    if (sent !== null && text.trim() === sent.trim()) setText("");
  }

  const send = () => {
    const message = text.trim();
    if (message === "" || running || disabled || pictureBusy) return;
    if (cycle !== null) {
      setAsks(true);
      return;
    }
    sendNow(message);
  };
  const sendNow = (message: string) => {
    // Pictures go to a provider only after the person agreed to it in Hotend's own dialog,
    // asked before the first one; without agreement the message stays in the box.
    const provider = settings?.provider?.kind;
    if (waiting.length > 0 && provider !== undefined && !pictureConsents(settings).some((one) => one.provider === provider)) {
      setPictureBusy(true);
      setPictureNote(S.talk.pictures.asking);
      void pending
        .attachment_consent_ask(provider)
        .then(
          async (answer) => {
            if (!answer.agreed) {
              setPictureNote(S.talk.pictures.notAgreed);
              return;
            }
            setPictureNote(null);
            await refreshHost();
            setText("");
            void sendMessage(message);
          },
          (error: unknown) => {
            setPictureNote(refusalText(error));
          },
        )
        .finally(() => {
          setPictureBusy(false);
        });
      return;
    }
    setPictureNote(null);
    setText("");
    void sendMessage(message);
  };

  return (
    <div className="shrink-0 border-t border-app-line p-3">
      {disabledReason}
      {look !== null && current !== null && !disabled ? (
        <p className="t-caption mb-2 text-app-text-2">{S.talk.olderVersion(current)}</p>
      ) : null}
      {waiting.length > 0 ? (
        <ul className="mb-2 flex flex-wrap gap-2" data-testid="message-pictures">
          {waiting.map((picture, index) => (
            <li key={picture.sha256} className="relative" data-testid={`message-picture-${index + 1}`}>
              <img
                src={`data:image/png;base64,${picture.preview_png_base64}`}
                alt={S.talk.pictures.alt(index + 1)}
                title={picture.name ? plainLine(picture.name, 80) : undefined}
                className="size-14 rounded border border-app-line object-cover"
              />
              <Button
                variant="secondary"
                size="icon-xs"
                className="absolute -top-1.5 -right-1.5 rounded-full"
                disabled={pictureBusy || running}
                aria-label={S.talk.pictures.removeOne(index + 1)}
                data-testid={`message-picture-remove-${index + 1}`}
                onClick={() => {
                  pictureAct(() => detachPicture(picture.sha256));
                }}
              >
                <X strokeWidth={2} />
              </Button>
            </li>
          ))}
        </ul>
      ) : null}
      {noReview !== null && cycle === null ? (
        <p className="t-caption mb-2 text-app-text-2" role="status" data-testid="no-review">
          {noReview}
        </p>
      ) : null}
      {cycle !== null ? (
        <div className="mb-2 space-y-2" data-testid="review-cycle" data-step={cycle.step?.step}>
          <div className="flex items-center gap-2">
            <Spinner className="size-3.5 shrink-0 text-app-text-2" />
            <p className="t-caption min-w-0 flex-1 text-app-text-2" role="status" data-testid="review-line">
              {cycleLine(cycle)}
            </p>
            <Button
              variant="outline"
              size="sm"
              aria-label={S.review.stop}
              disabled={cycle.stopping}
              data-testid="review-stop"
              onClick={() => void stopCycle()}
            >
              {S.review.stopShort}
            </Button>
          </div>
          {asks ? (
            <div role="alert" className="flex flex-wrap items-center gap-2" data-testid="review-ask">
              <p className="t-ui w-full">{S.review.ask}</p>
              <Button
                size="sm"
                disabled={cycle.stopping}
                data-testid="review-stop-send"
                onClick={() => {
                  const message = text.trim();
                  void stopCycle().then((ended) => {
                    if (ended && message !== "") sendNow(message);
                  });
                }}
              >
                {S.review.stopAndSend}
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={cycle.stopping}
                data-testid="review-wait"
                onClick={() => {
                  setAsks(false);
                  field.current?.focus();
                }}
              >
                {S.review.wait}
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}
      <div className="relative">
        <textarea
          ref={field}
          id="hotend-composer"
          rows={1}
          value={running ? "" : text}
          disabled={disabled}
          // Read-only, not disabled, while Hotend works: the box keeps the focus, so the
          // maker can type the moment the run ends.
          readOnly={running}
          aria-label={empty ? S.talk.placeholderEmpty : S.talk.placeholder}
          placeholder={running ? S.talk.working : empty ? S.talk.placeholderEmpty : S.talk.placeholder}
          onChange={(event) => {
            setText(event.target.value);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault();
              send();
            }
          }}
          className="t-body block [field-sizing:content] min-h-[2.5rem] w-full resize-none rounded-control border border-app-control bg-app-raised py-[8.5px] pr-[4.75rem] pl-3 text-app-text placeholder:text-app-text-3 disabled:opacity-100 disabled:placeholder:text-app-text-2 read-only:placeholder:text-app-text-2"
        />
        <div className="absolute right-1.5 bottom-1.5 flex gap-1">
          <Tooltip label={S.talk.pictures.attach} side="top">
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={S.talk.pictures.attach}
              data-testid="message-picture-add"
              disabled={disabled || running || pictureBusy}
              onClick={() => {
                pictureAct(attachPicture);
              }}
            >
              <ImagePlus strokeWidth={1.5} />
            </Button>
          </Tooltip>
          {running ? (
            <Tooltip label={run.stopping ? S.verdict.stopping : S.talk.stop} side="top">
              <Button
                variant="outline"
                size="icon-sm"
                aria-label={S.talk.stop}
                data-testid="stop-run"
                disabled={run.stopping}
                onClick={() => {
                  void cancelRun();
                  // The button goes away when the run does: the keyboard stays in the box.
                  field.current?.focus();
                }}
              >
                <Square className="size-4" strokeWidth={1.5} />
              </Button>
            </Tooltip>
          ) : (
            <Tooltip label={S.talk.send} side="top">
              <Button
                variant={text.trim() === "" || disabled ? "ghost" : "secondary"}
                size="icon-sm"
                aria-label={S.talk.send}
                disabled={text.trim() === "" || disabled}
                onClick={send}
                className={cn(text.trim() !== "" && !disabled && "bg-app-text text-app-bg hover:bg-app-text")}
              >
                <ArrowUp strokeWidth={2} />
              </Button>
            </Tooltip>
          )}
        </div>
      </div>
      {pictureNote === null ? null : (
        <p className="t-caption mt-2 text-app-text-2" role="status" data-testid="message-pictures-note">
          {pictureNote}
        </p>
      )}
    </div>
  );
}

/** In place of the message box of an archived chat: one line, with Bring back when the
 *  window can bring a chat back. */
export function ArchivedLine({ onBringBack }: { onBringBack?: () => void }) {
  return (
    <div className="flex shrink-0 items-center justify-between gap-2 border-t border-app-line p-3" data-testid="archived-line">
      <p className="t-caption text-app-text-2">{S.chats.archivedLine}</p>
      {onBringBack ? (
        <Button variant="outline" size="sm" onClick={onBringBack} data-testid="bring-back">
          {S.chats.bringBack}
        </Button>
      ) : null}
    </div>
  );
}

/** The chat actions the window gives the conversation; without them its list has no button
 *  for them. */
export type ChatActions = {
  onCreate(fromVersion: number, name: string | null): Promise<void>;
  onRename(chatId: string, name: string): Promise<void>;
  /** `archived` false brings the chat back. */
  onArchive(chatId: string, archived: boolean): Promise<void>;
};

export function Conversation({
  projectId,
  onBringBack,
  chatActions,
}: {
  projectId: string;
  onBringBack?: (chatId: string) => void;
  chatActions?: ChatActions;
}) {
  const navigate = useNavigate();
  const detail = useHotend((state) => state.project);
  const results = useHotend((state) => state.results);
  const provenOf = useHotend((state) => state.proven);
  const projectRun = useHotend((state) => state.run);
  const unread = useHotend((state) => state.unread[projectId]);
  const showChat = useHotend((state) => state.showChat);
  // A run's stream, its message and its error are shown in the chat it was sent in only.
  const elsewhere = projectRun !== null && detail !== null && projectRun.chatId !== detail.chat.id;
  const run = elsewhere ? null : projectRun;
  const sentHere = useHotend((state) => state.sent);
  const locked = useHotend(chatLock);
  const cycle = useHotend(cycleOf);
  const working = projectRun?.status === "running" ? projectRun.chatId : (cycle?.chatId ?? null);
  const sent = elsewhere ? null : sentHere;
  const sendError = useHotend((state) => state.sendError);
  const lastMessage = useHotend((state) => state.lastMessage);
  const look = useHotend((state) => state.look);
  const lookAt = useHotend((state) => state.lookAt);
  const sendMessage = useHotend((state) => state.sendMessage);
  const talk = useHost(canTalk);
  const fillComposer = useStudioUi((state) => state.fillComposer);
  const scroller = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);

  // A run taken up after a reload that has ended has only a part of its text: the stored
  // conversation draws it, and the live section keeps what only the run knows (its error).
  const storedOnly = run !== null && run.resumed && run.status !== "running";
  const liveId = run === null || storedOnly ? null : run.runId;
  const liveVersions = useMemo(() => new Set(storedOnly ? [] : run?.marks.map((mark) => mark.version)), [run?.marks, storedOnly]);
  const items = useMemo(() => (detail ? storedItems(detail, liveId, liveVersions) : []), [detail, liveId, liveVersions]);
  const currentVersion = currentOf(detail);
  const stage = look ?? currentVersion;
  const beforeFirstMessage = detail !== null && detail.transcript.length === 0 && sent === null && run === null;
  const empty = beforeFirstMessage && detail.versions.length === 0;
  const showStepIntro =
    beforeFirstMessage && !detail.chat.archived && currentVersion !== null &&
    versionOf(detail, currentVersion)?.origin === "import_step";

  // Stays at the newest line while the maker has not scrolled away from it.
  useLayoutEffect(() => {
    const element = scroller.current;
    if (element && pinned.current) element.scrollTop = element.scrollHeight;
  });

  const userShown = run !== null && detail?.transcript.some((entry) => entry.run_id === run.runId && isMessage(entry));
  const proposal = run ? proposedPrint(run) : null;

  const marker = (version: Version) =>
    detail ? (
      <VersionMarker
        key={`v${version.number}`}
        version={version}
        detail={detail}
        results={results}
        provenOf={provenOf}
        onStage={stage === version.number}
        onLook={() => {
          void lookAt(version.number);
          void navigate(`/hotend/p/${projectId}/design`);
        }}
      />
    ) : null;

  return (
    <div className="flex h-full min-h-0 flex-col bg-app-panel" data-testid="conversation">
      {detail ? (
        <ChatList
          chats={detail.chats}
          shownId={detail.chat.id}
          workingId={working}
          unread={unread ?? []}
          onShow={(chatId) => void showChat(chatId)}
          newChat={
            chatActions
              ? {
                  versions: detail.versions.map((version) => version.number),
                  preselect: stage,
                  busy: working === null ? null : S.chats.busy,
                  onCreate: chatActions.onCreate,
                }
              : undefined
          }
          onRename={chatActions?.onRename}
          onArchive={chatActions?.onArchive}
        />
      ) : null}
      <div
        ref={scroller}
        role="log"
        aria-label={S.titlebar.conversation}
        tabIndex={0}
        className="app-scroll app-ring-inset min-h-0 flex-1 space-y-3 overflow-y-auto p-4"
        onScroll={(event) => {
          const element = event.currentTarget;
          pinned.current = element.scrollHeight - element.scrollTop - element.clientHeight < 48;
        }}
      >
        {empty ? (
          <div className="flex flex-col gap-2 pt-1">
            {S.suggestions.map((suggestion) => (
              <Button
                key={suggestion}
                variant="outline"
                className="h-auto justify-start border-app-line px-3 py-2 text-left font-normal whitespace-normal text-app-text-2 hover:text-app-text"
                onClick={() => {
                  fillComposer(suggestion);
                }}
              >
                {suggestion}
              </Button>
            ))}
          </div>
        ) : null}

        {showStepIntro ? (
          <div className="space-y-1" data-testid="step-intro">
            <p className="t-body text-app-text">{S.talk.importedStep}</p>
            <p className="t-ui text-app-text-2">{S.talk.importedHint}</p>
          </div>
        ) : null}

        {items.map((item) =>
          item.type === "version" ? (
            marker(item.version)
          ) : item.type === "answer-cut" ? (
            <AnswerCut key={`cut-${item.key}`} />
          ) : item.type === "stopped" ? (
            <p key={`s${item.key}`} className="t-ui text-app-text-2" data-testid="stopped-stored">
              {item.at === null ? S.talk.stoppedNothing : S.talk.stoppedAt(item.at)}
            </p>
          ) : item.entry.role === REVIEWER ? (
            <ToDesigner key={`e${item.entry.id}`} text={item.entry.text} />
          ) : item.entry.role === NOTE ? (
            <ReviewNote key={`e${item.entry.id}`} text={item.entry.text} />
          ) : item.entry.role === "user" ? (
            <div key={`e${item.entry.id}`}>
              <Speaker>{S.talk.you}</Speaker>
              <p className="t-body rounded-card bg-app-subtle px-3 py-2 break-words whitespace-pre-wrap text-app-text">
                {item.entry.text}
              </p>
            </div>
          ) : (
            <div key={`e${item.entry.id}`} className={cn(!item.entry.remembered && "opacity-60")} data-testid="stored-answer">
              <Speaker>{S.talk.hotend}</Speaker>
              {item.segments ? (
                <div className="space-y-3">
                  {item.segments.map((segment, index) =>
                    segment.type === "text" ? (
                      <Markdown key={index} text={segment.text} />
                    ) : (
                      (() => {
                        const version = versionOf(detail, segment.version);
                        return version ? marker(version) : null;
                      })()
                    ),
                  )}
                </div>
              ) : (
                <Markdown text={item.entry.text} />
              )}
              {item.research && item.entry.run_id !== run?.runId ? <ResearchAction need={item.research} /> : null}
              {item.entry.run_id !== run?.runId ? (
                <Steps steps={item.steps.map((text, index) => ({ id: String(index), text }))} />
              ) : null}
              {!item.entry.remembered ? <p className="t-caption mt-1 text-app-text-2">{S.talk.notRemembered}</p> : null}
            </div>
          ),
        )}

        {sent !== null && !userShown ? (
          <div>
            <Speaker>{S.talk.you}</Speaker>
            <p className="t-body rounded-card bg-app-subtle px-3 py-2 break-words whitespace-pre-wrap text-app-text">{sent}</p>
          </div>
        ) : null}

        {run && !(storedOnly && run.status !== "error" && run.status !== "budget") ? (
          <div data-testid="live-run" data-status={run.status} data-resumed={run.resumed || undefined}>
            <Speaker>{S.talk.hotend}</Speaker>
            <div className="space-y-3">
              {(storedOnly ? [] : runSegments(run)).map((segment, index) =>
                segment.type === "text" ? (
                  <Markdown key={index} text={segment.text} />
                ) : (
                  (() => {
                    const version = versionOf(detail, segment.version);
                    return version ? marker(version) : null;
                  })()
                ),
              )}
            </div>
            {run.research !== null && run.status !== "running" && !storedOnly ? <ResearchAction need={run.research} /> : null}
            {run.answerCut && !storedOnly ? <AnswerCut /> : null}
            <WorkLine run={run} />
            {run.status === "cancelled" ? (
              <p className="t-ui text-app-text-2" data-testid="stopped">
                {currentVersion === null ? S.talk.stoppedNothing : S.talk.stoppedAt(currentVersion)}
              </p>
            ) : null}
            {proposal ? (
              <div className="app-enter mt-2 space-y-2 rounded-card border border-app-line bg-app-raised p-3 shadow-1">
                <p className="t-ui-strong">{S.talk.proposed}</p>
                {proposal.note ? <p className="t-ui text-app-text-2">“{proposal.note}”</p> : null}
                <Button variant="outline" size="sm" onClick={() => void navigate(`/hotend/p/${projectId}/print`)}>
                  {S.talk.goPrint}
                </Button>
              </div>
            ) : null}
          </div>
        ) : null}

        {(sendError && !elsewhere) || run?.status === "error" || run?.status === "budget" ? (
          <RunError
            run={run}
            sendErrorKind={sendError !== null}
            onRetry={(text) => {
              const message = text ?? lastMessage;
              if (message) void sendMessage(message);
            }}
          />
        ) : null}
      </div>

      {detail?.chat.archived ? (
        <ArchivedLine onBringBack={onBringBack ? () => onBringBack(detail.chat.id) : undefined} />
      ) : (
        <Composer
          empty={detail?.versions.length === 0}
          disabledReason={
            locked !== null ? (
              <p className="t-caption mb-2 text-app-text-2" data-testid="chat-busy">
                {locked}
              </p>
            ) : talk ? null : (
              <div className="mb-2 flex items-center justify-between gap-2">
                <p className="t-caption text-app-text-2">{S.talk.noKey}</p>
                <Button variant="outline" size="sm" onClick={() => void navigate("/settings/ai")}>
                  {S.runError.openSettings}
                </Button>
              </div>
            )
          }
        />
      )}
    </div>
  );
}
