// PROOF (DESIGN_SPEC 5.2): one line per kind of check, grouped by scope, failing lines
// first. Only the first problem is open. An open line says what it found in one sentence
// of the window's; the engine's own sentences are behind "Details".
import { ChevronDown, ChevronRight } from "lucide-react";
import { useNavigate } from "react-router";

import { Button } from "@/components/ui/button";
import { Tooltip } from "@/components/ui/tooltip";
import { useHost } from "@/host/core-context";
import { canTalk } from "@/host/store";
import { H } from "@/host/strings";
import type { EngineResult, PrintRows, ProvenGuess } from "@/lib/core";
import { cn } from "@/lib/utils";

import { Flash, SectionLabel, StatusIcon } from "../bits";
import { quantityWords } from "../calibration";
import { chatLock, currentOf } from "../chats";
import { useHotend } from "../context";
import { partWords } from "../format";
import { proofOf, readable, type CheckOutcome, type ProofCounts, type ProofGroup, type ProofLine } from "../proof";
import { versionOf } from "../store";
import { S } from "../strings";
import { StepExport } from "../TitleBar";
import { useStudioUi } from "../ui";
import { RuleDetails } from "./RuleDetails";
import { SplitCopy } from "./SplitCopy";

/** "1 problem · 10 pass · 3 notes": the problems first and in the colour of a problem. */
export function Counts({ counts, className, short = false }: { counts: ProofCounts; className?: string; short?: boolean }) {
  const open = S.proof.rest(counts.measure, counts.note) || null;
  // A group has one line of room: what is open, and the passes only where nothing is.
  const rest = (short && (counts.problem > 0 || open !== null) ? [open] : [counts.pass > 0 ? S.proof.passNumber(counts.pass) : null, open]).filter(
    (part): part is string => part !== null,
  );
  return (
    <span className={className}>
      {counts.problem > 0 ? <span className="font-medium text-app-fail">{S.proof.problems(counts.problem)}</span> : null}
      {counts.problem > 0 && rest.length > 0 ? " · " : null}
      {rest.join(" · ")}
    </span>
  );
}

function Line({
  line,
  busy,
  specs,
  first,
}: {
  line: ProofLine;
  busy: boolean;
  specs: EngineResult["param_specs"];
  /** The first problem of the list: the one line that is open by itself. */
  first: boolean;
}) {
  const navigate = useNavigate();
  const override = useStudioUi((state) => state.openLines[line.key]);
  const toggleLine = useStudioUi((state) => state.toggleLine);
  const openSizeRow = useStudioUi((state) => state.openSizeRow);
  const scrollTo = useStudioUi((state) => state.scrollTo);
  const fillComposer = useStudioUi((state) => state.fillComposer);
  const solo = useStudioUi((state) => state.solo);
  const shown = useStudioUi((state) => state.spot?.line === line.key);
  const showOnly = useStudioUi((state) => state.showOnly);
  const sendMessage = useHotend((state) => state.sendMessage);
  const running = useHotend((state) => state.run?.status === "running");
  const chatLocked = useHotend(chatLock);
  const reading = useHotend((state) => state.look !== null);
  const rebuilding = useHotend((state) => state.rebuild !== null);
  const rebuildCurrent = useHotend((state) => state.rebuildCurrent);
  // Whether this printer was measured, and whether the version on the stage was built since.
  const calibration = useHotend((state) => state.calibration ?? null);
  const measuredAt = calibration?.at ?? null;
  const builtAt = useHotend((state) => versionOf(state.project, state.look ?? currentOf(state.project))?.created_at_ms ?? null);
  const fits: "general" | "stale" | "measured" =
    !line.uncalibrated || measuredAt === null ? "general" : builtAt !== null && builtAt < measuredAt ? "stale" : "measured";
  const talk = useHost(canTalk);

  const detailsKey = `details:${line.key}`;
  const details = useStudioUi((state) => state.openLines[detailsKey] ?? false);
  const open = override ?? first;
  const failing = line.status === "fail" || line.unmet;
  const part = line.spot?.part ?? (line.parts.length === 1 ? (line.parts[0] ?? null) : null);
  const askLocked = chatLocked ?? (running ? S.proof.whileRun : talk ? null : S.proof.noRun);
  const skipped = line.status === "skipped";

  return (
    <div
      data-testid="proof-line"
      data-key={line.key}
      data-status={line.status}
      data-standing={line.unmet ? "problem" : undefined}
      data-scroll={failing ? "problem" : line.incomplete ? "incomplete" : line.icon === "note" && !skipped ? "note" : undefined}
    >
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          toggleLine(line.key, !open);
        }}
        className="flex min-h-7 w-full items-start gap-2 rounded-control py-[5px] text-left hover:bg-app-hover"
      >
        <StatusIcon
          kind={busy ? "busy" : line.icon}
          label={busy ? S.proof.status.busy : S.proof.status[line.icon]}
          className="mt-px"
        />
        <span className={cn("t-ui min-w-0 flex-1", skipped ? "text-app-text-3" : "text-app-text")}>
          {line.uncalibrated && fits === "measured" ? S.proof.calibratedTitle((calibration?.guessed.length ?? 0) > 0) : line.title}
        </span>
        {open ? (
          <ChevronDown className="mt-px size-4 shrink-0 text-app-text-3" strokeWidth={1.5} aria-hidden />
        ) : (
          <ChevronRight className="mt-px size-4 shrink-0 text-app-text-3" strokeWidth={1.5} aria-hidden />
        )}
      </button>
      {open ? (
        <div className="space-y-1.5 pr-1 pb-2 pl-6">
          {line.summary ? (
            <p className="t-ui text-app-text" data-testid="proof-summary">
              {line.summary}
            </p>
          ) : null}
          {line.fixed ? <p className={cn("t-ui", line.summary ? "text-app-text-2" : "text-app-text")}>{line.fixed}</p> : null}
          {line.rule ? <RuleDetails rule={line.rule} readOnly={reading} /> : null}
          {line.guessed.length > 0 ? (
            <p className="flex flex-wrap gap-x-3 gap-y-1">
              {line.guessed.map((name) => (
                <button
                  key={name}
                  type="button"
                  className="t-ui inline-flex min-h-7 items-center rounded-tag text-app-accent underline-offset-2 hover:underline"
                  onClick={() => {
                    openSizeRow(name, true);
                    scrollTo("measure");
                  }}
                >
                  {specs?.[name]?.label ?? name}
                </button>
              ))}
            </p>
          ) : null}
          {line.uncalibrated ? (
            <p className="t-ui text-app-text-2" data-testid="fits-state" data-fits={fits}>
              {fits === "general"
                ? S.proof.uncalibrated
                : fits === "stale"
                  ? S.proof.calibratedSince
                  : // Only what the printer's table says was measured is called measured.
                    S.proof.calibratedPartly(
                      line.unsure ?? 1,
                      quantityWords(calibration?.measured ?? [], H.calibration.quantities),
                      calibration && calibration.guessed.length > 0 ? quantityWords(calibration.guessed, H.calibration.quantities) : null,
                    )}
            </p>
          ) : null}
          {failing || line.uncalibrated || ((line.asksMeasurement || line.asksUse === true) && !reading) ? (
            <div className="flex flex-wrap gap-2 pt-1" data-testid="proof-actions">
              {line.viewingOnly && !reading ? (
                <StepExport trigger={<Button size="sm" variant="outline" disabled={busy || running}>{S.project.exportStep}</Button>} />
              ) : failing && !reading ? (
                <Tooltip label={askLocked} wrap>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={askLocked !== null}
                    onClick={() => {
                      const sentence = line.rule
                        ? [line.rule.name, line.rule.expression, line.rule.offsets, line.rule.summary].filter(Boolean).join(" · ")
                        : line.summary ?? line.entries[0]?.message ?? line.title;
                      void sendMessage(S.proof.fixMessage(sentence));
                    }}
                  >
                    {S.verdict.askFix}
                  </Button>
                </Tooltip>
              ) : null}
              {failing && part !== null ? (
                <Button
                  variant="ghost"
                  size="sm"
                  aria-pressed={shown && solo === part}
                  data-testid="proof-show-me"
                  onClick={() => {
                    if (shown && solo === part) showOnly(null);
                    else showOnly(part, { line: line.key, part, at: line.spot?.at ?? null, label: line.spot?.label ?? null });
                  }}
                >
                  {shown && solo === part ? S.verdict.showAll : S.verdict.showMe}
                </Button>
              ) : null}
              {line.uncalibrated && fits === "stale" && !reading ? (
                <Button variant="outline" size="sm" disabled={rebuilding || running || chatLocked !== null} onClick={() => void rebuildCurrent()} data-testid="rebuild-measured">
                  {S.proof.rebuildWithMeasurements}
                </Button>
              ) : null}
              {line.uncalibrated && fits !== "stale" ? (
                <Button variant="outline" size="sm" onClick={() => void navigate("/settings/calibration")}>
                  {S.proof.openCalibration}
                </Button>
              ) : null}
              {line.asksMeasurement && !reading ? (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    fillComposer(S.proof.tellMeasuredText);
                  }}
                >
                  {S.proof.tellMeasured}
                </Button>
              ) : null}
              {line.asksUse === true && !reading ? (
                <Button
                  variant="outline"
                  size="sm"
                  data-testid="proof-ask-use"
                  onClick={() => {
                    fillComposer(S.purpose.ask);
                  }}
                >
                  {S.proof.askContract}
                </Button>
              ) : null}
            </div>
          ) : null}
          {/* The engine's own sentences come last: the explanation and what to do are read first. */}
          {line.entries.length > 0 ? (
            <div>
              <button
                type="button"
                aria-expanded={details}
                data-testid="proof-details"
                onClick={() => {
                  toggleLine(detailsKey, !details);
                }}
                className="t-caption inline-flex min-h-7 items-center gap-0.5 rounded-tag pr-1 text-app-text-2 hover:text-app-text"
              >
                {details ? (
                  <ChevronDown className="size-3.5" strokeWidth={1.5} aria-hidden />
                ) : (
                  <ChevronRight className="size-3.5" strokeWidth={1.5} aria-hidden />
                )}
                {S.proof.details}
              </button>
              {details
                ? line.entries.map((entry, index) => (
                    <p key={index} className="t-caption break-words pb-1 text-app-text-3" data-testid="proof-entry">
                      {entry.part ? <span className="font-medium text-app-text-2">{partWords(entry.part)}: </span> : null}
                      {readable(entry.message)}
                    </p>
                  ))
                : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function Group({
  group,
  busy,
  specs,
  firstProblem,
}: {
  group: ProofGroup;
  busy: boolean;
  specs: EngineResult["param_specs"];
  firstProblem: string | null;
}) {
  const key = `group:${group.id}`;
  const override = useStudioUi((state) => state.openLines[key]);
  const toggleLine = useStudioUi((state) => state.toggleLine);
  const allPass = group.shown > 0 && group.passed === group.shown;
  const counts = group.counts;
  const open = override ?? !allPass;
  return (
    <div data-testid={`proof-group-${group.id}`}>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          toggleLine(key, !open);
        }}
        className="flex h-7 w-full items-center justify-between gap-2 rounded-control text-left hover:bg-app-hover"
      >
        <span className="t-caption shrink-0 whitespace-nowrap text-app-text-2">{group.title}</span>
        {busy ? (
          <span className="t-caption num text-app-text-3">{S.proof.busy}</span>
        ) : (
          <Counts counts={counts} short className="t-caption num min-w-0 truncate text-app-text-3" />
        )}
      </button>
      {open && group.id === "rules" ? <p className="t-caption pb-1 text-app-text-2">{S.rules.scope}</p> : null}
      {open
        ? group.lines.map((line) => <Line key={line.key} line={line} busy={busy} specs={specs} first={line.key === firstProblem} />)
        : null}
    </div>
  );
}

/** What the core shows of the version (`print_rows`): its rows as they come, one status row
 *  each, in the strip's own layout, under the title of their kind. */
function VerdictRows({ shown }: { shown: PrintRows | null | undefined }) {
  const rebuild = useHotend((state) => state.rebuildCurrent);
  const disabled = useHotend((state) => state.rebuild !== null || state.run?.status === "running" || chatLock(state) !== null);
  const current = useHotend((state) => state.look === null);
  if (!shown || shown.rows.length === 0) return null;
  return (
    <div className="pb-2" data-testid="proof-verdict">
      <p className="t-caption flex h-7 items-center text-app-text-2" data-testid="proof-verdict-title">
        {shown.kind === "summary" ? S.printVerdict.summaryTitle : S.printVerdict.title}
      </p>
      {shown.rows.map((row) => (
        <p key={row.key} className="t-ui flex items-start gap-2 py-[5px] text-app-text-2" data-testid={`verdict-${row.key}`}>
          <StatusIcon kind={row.kind} label={S.printVerdict.status[row.kind]} className="mt-px" />
          <span className="min-w-0 flex-1">{row.text}</span>
        </p>
      ))}
      {current && shown.rows.some((row) => row.key === "other_settings") ? (
        <Button variant="outline" size="sm" disabled={disabled} onClick={() => void rebuild()} data-testid="recheck-settings">
          {S.verdict.recheckSettings}
        </Button>
      ) : null}
    </div>
  );
}

const OUTCOME_ICON = { passed: "ok", failed: "problem", unverified: "question", review: "note" } as const;

function CheckSummary({ scope, outcome, busy }: { scope: "design" | "printer"; outcome: CheckOutcome; busy: boolean }) {
  return (
    <div className="flex min-h-7 flex-wrap items-center justify-between gap-x-2" data-testid={`proof-${scope}`}>
      <dt className="t-ui font-medium text-app-text">{S.proof.scopes[scope]}</dt>
      <dd className="t-ui flex items-center gap-1.5 text-app-text-2">
        <StatusIcon kind={busy ? "busy" : OUTCOME_ICON[outcome]} />
        {busy ? S.proof.status.busy : S.proof.outcomes[outcome]}
      </dd>
    </div>
  );
}

export function Proof({
  result,
  rows,
  proven = [],
}: {
  result: EngineResult | undefined;
  rows?: PrintRows | null;
  /** The version's guesses a person's own report of a print proves (`VersionDetail.proven`). */
  proven?: readonly ProvenGuess[];
}) {
  const busy = useHotend((state) => state.rebuild !== null);
  const reading = useHotend((state) => state.look !== null);
  const fillComposer = useStudioUi((state) => state.fillComposer);
  const proof = proofOf(result, proven);
  return (
    <section aria-labelledby="proof-title" data-testid="proof">
      <SectionLabel
        id="proof-title"
        aside={
          <Flash
            of={busy ? "busy" : JSON.stringify(proof.counts)}
            className="t-caption num -ml-1 rounded-tag px-1 whitespace-nowrap text-app-text-2"
            data-testid="proof-count"
          >
            {busy ? S.proof.busy : proof.shown > 0 ? <Counts counts={proof.counts} /> : null}
          </Flash>
        }
      >
        {S.proof.title}
      </SectionLabel>
      <div aria-live="polite" aria-atomic="true" className="border-b border-app-line pb-2">
        <dl>
          <CheckSummary scope="design" outcome={proof.design} busy={busy} />
          <CheckSummary scope="printer" outcome={proof.printer} busy={busy} />
        </dl>
        {!busy ? (
          <p className="t-caption pt-1 text-app-text-2">
            {proof.printerOnlyBlock ? S.proof.reviewModel : proof.sharedWall ? S.proof.sharedWall : S.proof.scopeHint}
          </p>
        ) : null}
      </div>
      <SplitCopy />
      {proof.groups.map((group) =>
        group.id === "must" && !proof.hasContract ? (
          <div key={group.id} className="pb-2" data-testid="no-contract">
            <p className="t-caption flex h-7 items-center text-app-text-2">{group.title}</p>
            {/* What the product is for comes first, contract or not. */}
            {group.lines
              .filter((line) => line.key === "use")
              .map((line) => (
                <Line key={line.key} line={line} busy={busy} specs={result?.param_specs} first={false} />
              ))}
            <p className="t-ui flex items-start gap-2 py-[5px] text-app-text-2">
              <StatusIcon kind="skipped" label={S.proof.status.skipped} className="mt-px" />
              <span className="min-w-0 flex-1">{S.proof.noContract}</span>
            </p>
            {!reading ? (
              <div className="pl-6">
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    fillComposer(S.proof.askContractText);
                  }}
                >
                  {S.proof.askContract}
                </Button>
              </div>
            ) : null}
          </div>
        ) : (
          <Group key={group.id} group={group} busy={busy} specs={result?.param_specs} firstProblem={proof.firstProblem?.key ?? null} />
        ),
      )}
      <VerdictRows shown={rows} />
    </section>
  );
}
