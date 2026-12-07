// How a print came out (PROTOCOL 8.2, "Reports of a print"; DESIGN_SPEC 4.7): the question
// under a print whose file left Hotend, the person's answer, what follows a fit reported too
// tight or too loose, the fix proposal after a report of a bad print, the offer to keep the
// sticking settings of a print reported fine, the person's own pictures of the print, and the earlier prints that have no report yet. Every action comes in as a function: these
// parts call no command of their own, and nothing here starts, stops or blocks a print.
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NumberField } from "@/components/ui/number-field";
import { RadioGroup, RadioRow } from "@/components/ui/radio-group";
import { Segmented } from "@/components/ui/segmented";
import type { EngineResult, FixRequest, PersonPicture, PrintJob } from "@/lib/core";

import { SectionLabel, StatusIcon } from "../bits";
import { plainLine, sized } from "../format";
import { sizesOf } from "../sizes";
import { S } from "../strings";
import { MeasureRow } from "./Sizes";

/** The longest line of the person's own words the core keeps (`MAX_WORDS`). */
export const MAX_WORDS = 200;
/** How many earlier prints without a report get a row under the newest job. */
export const OLDER_ROWS = 3;
/** The most pictures a report keeps (`hotend_core::pictures::MAX_PER_REPORT`). */
export const MAX_PICTURES = 3;

const OUTCOMES = ["fine", "defects", "failed", "not_printed"] as const;
const ANSWERS = ["fits", "too_tight", "too_loose", "not_tried"] as const;
/** The answers about a characteristic of the use contract (a row of kind `use`). */
const USE_ANSWERS = ["yes", "no", "not_tried"] as const;
type Answer = (typeof ANSWERS)[number] | (typeof USE_ANSWERS)[number];

/** A report as the core takes it (`hotend_core::outcomes::PrintOutcomeInput`). */
export type ReportInput = {
  outcome: string;
  defects: string[];
  rows: { ref: string; answer: string; measured?: number }[];
  words: string | null;
};

/** The actions, from whoever shows these parts: the core's commands, or a test. */
export type ReportActions = {
  record(jobId: string, report: ReportInput): Promise<unknown>;
  keep(jobId: string): Promise<unknown>;
  sliceTestPiece(name: string): Promise<unknown>;
  /** Sends a report's fix proposal as it is; rejects with the core's refusal. */
  askFix(fix: FixRequest): Promise<unknown>;
  /** The person's pictures of a report; without them the report shows none. */
  pictures?: PictureActions;
};

/** The core's three picture commands. Adding opens the system's own picker: the page never
 *  names a file. */
export type PictureActions = {
  list(reportId: string): Promise<PersonPicture[]>;
  /** `null` when the person cancelled the picker. */
  add(reportId: string): Promise<PersonPicture[] | null>;
  remove(reportId: string, sha256: string): Promise<PersonPicture[]>;
  /**
   * Adds the picture to the shown chat's next message, after the person confirms in
   * Hotend's own dialog; false when they did not. Without it no picture offers it.
   */
  toChat?(reportId: string, sha256: string): Promise<boolean>;
};

/** The core's refusal as one line: its own message, which names the field. */
export function refusalText(error: unknown): string {
  const message = typeof error === "object" && error !== null && "message" in error ? (error as { message: unknown }).message : error;
  return plainLine(typeof message === "string" ? message : String(message), 300);
}

/** A refusal in the panel's inline error style. */
function Refused({ text }: { text: string | null }) {
  return text === null ? null : (
    <p className="t-caption text-app-fail" role="alert" data-testid="report-refused">
      {text}
    </p>
  );
}

const defectLabel = (id: string) => S.print.report.defects.find(([token]) => token === id)?.[1] ?? id;

/** The form a person reports a print with. */
export function ReportForm({ job, onRecord, onCancel }: { job: PrintJob; onRecord: ReportActions["record"]; onCancel?: () => void }) {
  const rows = job.report_rows ?? [];
  const end = job.detail.printer_end ?? null;
  // A failure the printer reported prefills "Failed during the print"; nothing else is
  // prefilled, and never a defect.
  const [outcome, setOutcome] = useState<string | null>(end?.suggested ?? null);
  const [defects, setDefects] = useState<string[]>([]);
  const [answers, setAnswers] = useState<Record<string, Answer>>({});
  const [measured, setMeasured] = useState<Record<string, number | null>>({});
  const [words, setWords] = useState("");
  const [saving, setSaving] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const takesDefects = outcome === "defects" || outcome === "failed";
  const takesRows = outcome !== null && outcome !== "not_printed";
  const ready = outcome !== null && (outcome !== "defects" || defects.length > 0);
  const save = () => {
    if (!ready) return;
    const said = plainLine(words, MAX_WORDS - 1);
    const report: ReportInput = {
      outcome,
      defects: takesDefects ? defects : [],
      rows: takesRows
        ? rows
            // An answer, or a measured size without one: a measurement is never dropped.
            .filter((row) => {
              const value = row.kind === "size" ? measured[row.ref] : null;
              return (answers[row.ref] ?? "not_tried") !== "not_tried" || (value !== null && value !== undefined && value > 0);
            })
            .map((row) => {
              const value = row.kind === "size" ? measured[row.ref] : null;
              return value !== null && value !== undefined && value > 0
                ? { ref: row.ref, answer: answers[row.ref] ?? "not_tried", measured: value }
                : { ref: row.ref, answer: answers[row.ref] ?? "not_tried" };
            })
        : [],
      words: said === "" ? null : said,
    };
    setSaving(true);
    setRefused(null);
    // A refusal is shown with the core's words; everything typed stays for another try.
    void onRecord(job.id, report)
      .catch((error: unknown) => {
        setRefused(refusalText(error));
      })
      .finally(() => {
        setSaving(false);
      });
  };
  return (
    <section className="space-y-3" aria-labelledby={`report-${job.id}`} data-testid="report-form">
      <SectionLabel id={`report-${job.id}`}>{S.print.report.title}</SectionLabel>
      {end ? (
        <div className="space-y-0.5" data-testid="report-printer-end">
          <p className="t-ui">{S.print.report.printerSays[end.ended]}</p>
          {end.words ? <p className="t-ui text-app-text-2">{S.print.report.printerWords(plainLine(end.words, 160))}</p> : null}
        </div>
      ) : null}
      <RadioGroup
        aria-labelledby={`report-${job.id}`}
        value={outcome ?? ""}
        onValueChange={(value) => {
          if (typeof value === "string") setOutcome(value);
        }}
        className="-mx-2"
      >
        {OUTCOMES.map((token) => (
          <RadioRow key={token} value={token}>
            <span data-testid={`report-outcome-${token}`}>{S.print.report.outcomes[token]}</span>
          </RadioRow>
        ))}
      </RadioGroup>
      {takesDefects ? (
        <fieldset className="space-y-1" data-testid="report-defects">
          <legend className="t-caption text-app-text-2">{S.print.report.defectsTitle}</legend>
          {S.print.report.defects.map(([token, label]) => (
            <label key={token} className="t-ui flex min-h-7 items-center gap-2">
              <Checkbox
                checked={defects.includes(token)}
                onCheckedChange={(checked) => {
                  setDefects(checked ? [...defects, token] : defects.filter((one) => one !== token));
                }}
                data-testid={`report-defect-${token}`}
              />
              <span className="min-w-0 flex-1">{label}</span>
            </label>
          ))}
        </fieldset>
      ) : null}
      {takesRows && rows.length > 0 ? (
        <div className="space-y-2" data-testid="report-rows">
          <p className="t-caption text-app-text-2">{S.print.report.rowsTitle}</p>
          {rows.map((row) => (
            <div key={row.ref} className="space-y-1" data-testid={`report-row-${row.ref}`}>
              <p className="t-ui min-w-0">
                {row.value !== null && row.value !== undefined ? `${row.label} ${sized(row.value, row.unit ?? "")}` : row.label}
              </p>
              <Segmented<Answer>
                size="sm"
                label={row.label}
                value={answers[row.ref] ?? "not_tried"}
                onChange={(answer) => {
                  setAnswers({ ...answers, [row.ref]: answer });
                }}
                segments={(row.kind === "use" ? USE_ANSWERS : ANSWERS).map((answer) => ({
                  value: answer,
                  label: S.print.report.answers[answer],
                  name: `${row.ref}=${answer}`,
                }))}
              />
              {/* A measured value goes only with a guessed size, in its unit. */}
              {row.kind === "size" ? (
                <div className="flex items-center gap-2" data-testid={`report-measured-${row.ref}`}>
                  <NumberField
                    label={`${S.print.report.measured}: ${row.label}`}
                    value={measured[row.ref] ?? null}
                    step={0.1}
                    onValueChange={(value) => {
                      setMeasured({ ...measured, [row.ref]: value });
                    }}
                    inputClassName="w-16"
                  />
                  <span className="t-ui text-app-text-2">{row.unit}</span>
                </div>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}
      <label className="block space-y-1">
        <span className="t-caption text-app-text-2">{S.print.report.words}</span>
        <Input
          value={words}
          maxLength={MAX_WORDS}
          onChange={(event) => {
            setWords(event.target.value);
          }}
          data-testid="report-words"
        />
      </label>
      {/* Next to the words: where the result and the words go. */}
      <p className="t-caption text-app-text-2" data-testid="report-seen-by-assistant">
        {S.print.report.seenByAssistant}
      </p>
      <Refused text={refused} />
      <div className="flex flex-wrap gap-2">
        <Button size="sm" disabled={!ready || saving} onClick={save} data-testid="report-send">
          {saving ? S.print.report.saving : S.print.report.send}
        </Button>
        {onCancel ? (
          <Button variant="ghost" size="sm" onClick={onCancel}>
            {S.print.report.cancel}
          </Button>
        ) : null}
      </div>
    </section>
  );
}

/**
 * The person's own pictures of a print, kept with their report: the previews the core drew
 * again, each with its cleaned file name, and, where `editable`, a way to add one (at most
 * three, from the system's picker) and to remove each. They stay on this computer: nothing
 * here sends a picture anywhere; one goes to the assistant only when the person uses it in
 * a chat. Read-only, it shows nothing for a report without pictures.
 */
export function ReportPictures({
  reportId,
  list,
  add,
  remove,
  toChat,
  editable,
}: PictureActions & { reportId: string; editable: boolean }) {
  const [shown, setShown] = useState<{ reportId: string; pictures: PersonPicture[] } | null>(null);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const [inChat, setInChat] = useState(false);
  useEffect(() => {
    let live = true;
    list(reportId).then(
      (pictures) => {
        if (live) setShown({ reportId, pictures });
      },
      (error: unknown) => {
        if (live) setRefused(refusalText(error));
      },
    );
    return () => {
      live = false;
    };
  }, [reportId, list]);
  const pictures = shown?.reportId === reportId ? shown.pictures : [];
  if (!editable && pictures.length === 0) return null;
  const sendToChat = (sha256: string) => {
    if (!toChat) return;
    setBusy(true);
    setRefused(null);
    setInChat(false);
    toChat(reportId, sha256)
      .then(
        (added) => {
          setInChat(added);
        },
        (error: unknown) => {
          setRefused(refusalText(error));
        },
      )
      .finally(() => {
        setBusy(false);
      });
  };
  const act = (call: () => Promise<PersonPicture[] | null>) => {
    setBusy(true);
    setRefused(null);
    setInChat(false);
    call()
      .then(
        (next) => {
          if (next !== null) setShown({ reportId, pictures: next });
        },
        (error: unknown) => {
          setRefused(refusalText(error));
        },
      )
      .finally(() => {
        setBusy(false);
      });
  };
  return (
    <section className="space-y-2" data-testid="report-pictures">
      <p className="t-ui-strong">{S.print.pictures.title}</p>
      {pictures.length > 0 ? (
        <ul className="grid grid-cols-3 gap-2">
          {pictures.map((picture, index) => (
            <li key={picture.sha256} className="space-y-1" data-testid={`picture-${index + 1}`}>
              <img
                src={`data:image/png;base64,${picture.preview_png_base64}`}
                alt={S.print.pictures.alt(index + 1)}
                className="aspect-square w-full rounded border border-app-line object-cover"
              />
              {picture.name ? <p className="t-caption truncate text-app-text-2">{plainLine(picture.name, 80)}</p> : null}
              {toChat ? (
                <Button
                  variant="ghost"
                  size="sm"
                  className="-ml-2"
                  disabled={busy}
                  aria-label={S.print.pictures.useOneInChat(index + 1)}
                  onClick={() => {
                    sendToChat(picture.sha256);
                  }}
                  data-testid={`picture-chat-${index + 1}`}
                >
                  {S.print.pictures.useInChat}
                </Button>
              ) : null}
              {editable ? (
                <Button
                  variant="ghost"
                  size="sm"
                  className="-ml-2"
                  disabled={busy}
                  aria-label={S.print.pictures.removeOne(index + 1)}
                  onClick={() => {
                    act(() => remove(reportId, picture.sha256));
                  }}
                  data-testid={`picture-remove-${index + 1}`}
                >
                  {S.print.pictures.remove}
                </Button>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      {editable ? (
        <>
          {pictures.length < MAX_PICTURES ? (
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => {
                act(() => add(reportId));
              }}
              data-testid="picture-add"
            >
              {busy ? S.print.pictures.adding : S.print.pictures.add}
            </Button>
          ) : (
            <p className="t-caption text-app-text-2" data-testid="pictures-full">
              {S.print.pictures.full}
            </p>
          )}
          <p className="t-caption text-app-text-2">{S.print.pictures.stays}</p>
        </>
      ) : null}
      {inChat ? (
        <p className="t-caption text-app-text-2" role="status" data-testid="pictures-in-chat">
          {S.print.pictures.inChat}
        </p>
      ) : null}
      {refused === null ? null : (
        <p className="t-caption text-app-fail" role="alert" data-testid="pictures-refused">
          {refused}
        </p>
      )}
    </section>
  );
}

/** The newest report of a job, as the person made it, and a way to correct it while reports remain. */
export function ReportSummary({ job, onCorrect, pictures }: { job: PrintJob; onCorrect?: () => void; pictures?: PictureActions }) {
  const report = job.outcome;
  if (!report) return null;
  const labels = new Map((job.report_rows ?? []).map((row) => [row.ref, row.label]));
  return (
    <section className="space-y-1" data-testid="report-summary">
      <SectionLabel>{S.print.report.summaryTitle}</SectionLabel>
      <p className="t-ui-strong" data-testid="report-summary-outcome">
        {S.print.report.outcomes[report.outcome] ?? report.outcome}
      </p>
      {report.simulated ? <p className="t-ui text-app-text-2">{S.print.report.simulated}</p> : null}
      {report.defects.length > 0 ? <p className="t-ui">{report.defects.map(defectLabel).join("; ")}</p> : null}
      <ul className="t-ui space-y-0.5 text-app-text-2">
        {report.rows
          .filter((row) => row.answer !== "not_tried" || (row.measured !== null && row.measured !== undefined))
          .map((row) => {
            const label = plainLine(labels.get(row.ref) ?? row.ref, 80);
            const measured = row.measured === null || row.measured === undefined ? null : String(row.measured);
            return (
              <li key={row.ref}>
                {row.answer === "not_tried" && measured !== null
                  ? S.print.report.measuredOnly(label, measured)
                  : S.print.report.answered(label, S.print.report.answers[row.answer] ?? row.answer, measured)}
              </li>
            );
          })}
      </ul>
      {report.words ? (
        <p className="t-ui text-app-text-2" data-testid="report-summary-words">
          {S.print.report.yourWords(plainLine(report.words, MAX_WORDS))}
        </p>
      ) : null}
      {job.reportable && onCorrect ? (
        <Button variant="outline" size="sm" onClick={onCorrect} data-testid="report-correct">
          {S.print.report.correct}
        </Button>
      ) : null}
      {pictures ? <ReportPictures reportId={report.id} {...pictures} editable /> : null}
    </section>
  );
}

/**
 * What follows each fit the newest report calls too tight or too loose: the guessed sizes it
 * rests on as the measure rows of Sizes, and the test piece whose region tries it, sliced the
 * way a test piece always is.
 */
export function FitFollowups({ job, result, onSliceTestPiece }: { job: PrintJob; result: EngineResult | undefined; onSliceTestPiece: ReportActions["sliceTestPiece"] }) {
  const followups = job.fit_followups ?? [];
  if (followups.length === 0) return null;
  const sizes = sizesOf(result).filter((size) => size.group === "measure");
  return (
    <section className="space-y-3" data-testid="fit-followups">
      {followups.map((followup) => (
        <div key={followup.requirement} className="space-y-1" data-testid={`followup-${followup.requirement}`}>
          <p className="t-ui-strong flex gap-2">
            <StatusIcon kind="question" className="mt-px" />
            <span className="min-w-0 flex-1">{S.print.report.followup(plainLine(followup.label, 80), S.print.report.answers[followup.answer] ?? followup.answer)}</span>
          </p>
          <p className="t-caption pl-6 text-app-text-2">{S.print.report.followupHelp}</p>
          {followup.sizes.map((printed) => {
            const size = sizes.find((one) => one.name === printed.name);
            return size ? (
              <MeasureRow
                key={printed.name}
                size={printed.measured === null || printed.measured === undefined ? size : { ...size, value: printed.measured }}
                locked={null}
                open
                span={null}
              />
            ) : null;
          })}
          {/* The test piece offer's own row and words: the button slices the region, it prints nothing. */}
          {followup.test_piece ? (
            <div className="flex min-h-9 items-center justify-between gap-3 pl-6">
              <span className="t-ui min-w-0">{plainLine(followup.test_piece.label, 80)}</span>
              <Button
                variant="outline"
                size="sm"
                onClick={() => void onSliceTestPiece(followup.test_piece?.name ?? "")}
                data-testid={`followup-piece-${followup.test_piece.name}`}
              >
                {S.prepare.testIt}
              </Button>
            </div>
          ) : null}
        </div>
      ))}
    </section>
  );
}

/**
 * The fix proposal under the newest report (`PrintJob.fix_request`, from the core alone): one
 * button opens the message as Hotend wrote it, in full, and only "Send" sends it, unchanged,
 * through the chat's own send. When a wrong fit rests on a guessed size that was not
 * measured, the measure rows and the test piece above come first and this says so. Nothing
 * here is reachable by the assistant: only a person's press sends.
 */
export function FixOffer({ job, onAsk }: { job: PrintJob; onAsk: ReportActions["askFix"] }) {
  const [open, setOpen] = useState(false);
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const fix = job.fix_request;
  if (!fix) return null;
  const done = sent === fix.report_id;
  return (
    <section className="space-y-2" data-testid="fix-offer">
      <p className="t-ui-strong">{S.print.report.fix.title}</p>
      {fix.measure_first ? (
        <p className="t-ui flex gap-2 text-app-text-2" data-testid="fix-measure-first">
          <StatusIcon kind="question" className="mt-px" />
          <span className="min-w-0 flex-1">{S.print.report.fix.measureFirst}</span>
        </p>
      ) : null}
      {fix.asked > 0 && !done ? (
        <p className="t-ui text-app-text-2" data-testid="fix-asked">
          {S.print.report.fix.asked(fix.asked)}
        </p>
      ) : null}
      {done ? (
        <p className="t-ui" role="status" data-testid="fix-sent">
          {S.print.report.fix.sent}
        </p>
      ) : open ? (
        <div className="space-y-2" data-testid="fix-preview">
          <p className="t-caption text-app-text-2">{S.print.report.fix.preview}</p>
          <pre className="t-ui max-h-64 overflow-auto whitespace-pre-wrap rounded border border-app-line p-2" data-testid="fix-message">
            {fix.message}
          </pre>
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              disabled={sending}
              onClick={() => {
                setSending(true);
                setRefused(null);
                void onAsk(fix)
                  .then(() => {
                    setSent(fix.report_id);
                    setOpen(false);
                  })
                  .catch((error: unknown) => {
                    setRefused(refusalText(error));
                  })
                  .finally(() => {
                    setSending(false);
                  });
              }}
              data-testid="fix-send"
            >
              {sending ? S.print.report.fix.sending : S.print.report.fix.send}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={sending}
              onClick={() => {
                setOpen(false);
                setRefused(null);
              }}
              data-testid="fix-cancel"
            >
              {S.print.report.fix.cancel}
            </Button>
          </div>
        </div>
      ) : (
        <>
          <p className="t-caption text-app-text-2">{S.print.report.fix.help}</p>
          <Button
            variant={fix.measure_first ? "outline" : "default"}
            size="sm"
            onClick={() => {
              setOpen(true);
            }}
            data-testid="fix-ask"
          >
            {S.print.report.fix.ask}
          </Button>
        </>
      )}
      <Refused text={refused} />
    </section>
  );
}

/** The offer to keep the sticking settings of a print reported fine as proven, from the core
 *  alone (`PrintJob.baseline_offer`: present exactly when keeping them would be taken),
 *  naming the proven settings it would replace when there are some. */
export function BaselineOffer({ job, onKeep }: { job: PrintJob; onKeep: ReportActions["keep"] }) {
  const [kept, setKept] = useState(false);
  const [keeping, setKeeping] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const offer = job.baseline_offer;
  if (!offer) return null;
  return (
    <section className="space-y-1" data-testid="baseline-offer">
      <p className="t-ui-strong">{S.print.report.keepTitle}</p>
      <p className="t-ui text-app-text-2">{S.print.report.keepUnder(plainLine(offer.printer_id, 64), plainLine(offer.plate_type, 64), plainLine(offer.material_id, 64))}</p>
      {offer.replaces ? (
        <p className="t-ui text-app-text-2" data-testid="baseline-replaces">
          {S.print.report.keepReplaces(plainLine(offer.replaces.printed_on, 10), plainLine(offer.replaces.source, 120))}
        </p>
      ) : null}
      {kept ? (
        <p className="t-ui" role="status">
          {S.print.report.kept}
        </p>
      ) : (
        <Button
          variant="outline"
          size="sm"
          disabled={keeping}
          onClick={() => {
            setKeeping(true);
            setRefused(null);
            void onKeep(job.id)
              .then(() => {
                setKept(true);
              })
              .catch((error: unknown) => {
                setRefused(refusalText(error));
              })
              .finally(() => {
                setKeeping(false);
              });
          }}
          data-testid="baseline-keep"
        >
          {S.print.report.keep}
        </Button>
      )}
      <Refused text={refused} />
    </section>
  );
}

/** The job the window asks a report of now: the newest that asks one. */
export function askedReport(jobs: readonly PrintJob[]): PrintJob | null {
  return jobs.find((job) => job.asks_report && job.detail.printer_end) ?? null;
}

/** The one line that asks how a print the printer reported ended came out: shown when the
 *  project opens, closed for this visit by "Not now", and its button opens the Print panel. */
export function ReportNotice({ jobs, onOpen }: { jobs: readonly PrintJob[]; onOpen(job: PrintJob): void }) {
  const [closed, setClosed] = useState<readonly string[]>([]);
  const job = askedReport(jobs);
  const end = job?.detail.printer_end ?? null;
  if (!job || !end || closed.includes(job.id)) return null;
  return (
    <div className="t-ui flex items-start gap-3 border-b border-app-line bg-app-raised px-4 py-2" role="status" data-testid="report-notice">
      <StatusIcon kind="note" className="mt-px" />
      <span className="min-w-0 flex-1">{S.print.report.notice(job.version, end.ended)}</span>
      <Button
        variant="ghost"
        size="sm"
        data-testid="report-notice-open"
        onClick={() => {
          onOpen(job);
        }}
      >
        {S.print.report.noticeOpen}
      </Button>
      <Button
        variant="ghost"
        size="sm"
        data-testid="report-notice-dismiss"
        onClick={() => {
          setClosed((now) => [...now, job.id]);
        }}
      >
        {S.print.report.noticeDismiss}
      </Button>
    </div>
  );
}

/** The earlier prints a row is shown for: after the newest job, the newest jobs of a real
 *  printer that take a report and have none, at most [`OLDER_ROWS`]. */
export function olderUnreported(jobs: readonly PrintJob[]): PrintJob[] {
  return jobs
    .slice(1)
    .filter((job) => job.reportable && (job.outcomes_count ?? 0) === 0 && job.delivery !== "simulated_printer")
    .slice(0, OLDER_ROWS);
}

/** "2026-12-01" of a job's last change, in the computer's own time zone. */
function dayOf(atMs: number): string {
  const at = new Date(atMs);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${String(at.getFullYear())}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
}

/** One compact row per earlier print without a report: it opens the same form, and "Not
 *  printed" says it never was. */
export function OlderReports({ jobs, onRecord }: { jobs: readonly PrintJob[]; onRecord: ReportActions["record"] }) {
  const [open, setOpen] = useState<string | null>(null);
  const [refused, setRefused] = useState<Record<string, string>>({});
  const older = olderUnreported(jobs);
  if (older.length === 0) return null;
  return (
    <section className="space-y-1" data-testid="older-reports">
      <p className="t-caption text-app-text-2">{S.print.report.olderTitle}</p>
      {older.map((job) =>
        open === job.id ? (
          <ReportForm
            key={job.id}
            job={job}
            onRecord={(id, report) =>
              onRecord(id, report).then(() => {
                setOpen(null);
              })
            }
            onCancel={() => {
              setOpen(null);
            }}
          />
        ) : (
          <div key={job.id} className="flex flex-wrap items-center gap-2" data-testid={`older-${job.id}`}>
            <span className="t-ui min-w-0 flex-1">
              {S.print.report.older(job.version, dayOf(job.updated_at_ms), S.print.report.how[job.delivery ?? ""] ?? "")}
            </span>
            <Button
              variant="ghost"
              size="xs"
              onClick={() => {
                setOpen(job.id);
              }}
              data-testid={`older-report-${job.id}`}
            >
              {S.print.report.report}
            </Button>
            <Button
              variant="ghost"
              size="xs"
              onClick={() => {
                setRefused((now) => ({ ...now, [job.id]: "" }));
                void onRecord(job.id, { outcome: "not_printed", defects: [], rows: [], words: null }).catch((error: unknown) => {
                  setRefused((now) => ({ ...now, [job.id]: refusalText(error) }));
                });
              }}
              data-testid={`older-not-printed-${job.id}`}
            >
              {S.print.report.notPrinted}
            </Button>
            {refused[job.id] ? (
              <div className="w-full">
                <Refused text={refused[job.id] ?? null} />
              </div>
            ) : null}
          </div>
        ),
      )}
    </section>
  );
}

/**
 * Everything about how the newest print came out, for the Print panel: the question while the
 * job takes a report and has none, else the summary with a way to correct it; what follows a
 * fit reported too tight or too loose; the offer to keep the sticking settings; and the rows of
 * earlier prints without a report. Nothing for a job whose file never left Hotend.
 */
export function PrintReport({
  job,
  jobs,
  result,
  actions,
}: {
  job: PrintJob;
  jobs: readonly PrintJob[];
  result: EngineResult | undefined;
  actions: ReportActions;
}) {
  const [correcting, setCorrecting] = useState(false);
  const reported = job.outcome !== null && job.outcome !== undefined;
  if (!job.reportable && !reported) return <OlderReports jobs={jobs} onRecord={actions.record} />;
  return (
    <div className="space-y-4" data-testid="print-report">
      {!reported || correcting ? (
        <ReportForm
          job={job}
          onRecord={(id, report) =>
            actions.record(id, report).then(() => {
              setCorrecting(false);
            })
          }
          onCancel={
            correcting
              ? () => {
                  setCorrecting(false);
                }
              : undefined
          }
        />
      ) : (
        <ReportSummary
          job={job}
          onCorrect={() => {
            setCorrecting(true);
          }}
          pictures={actions.pictures}
        />
      )}
      {reported && !correcting ? <FitFollowups job={job} result={result} onSliceTestPiece={actions.sliceTestPiece} /> : null}
      {reported && !correcting ? <FixOffer job={job} onAsk={actions.askFix} /> : null}
      {reported && !correcting ? <BaselineOffer job={job} onKeep={actions.keep} /> : null}
      <OlderReports jobs={jobs} onRecord={actions.record} />
    </div>
  );
}
