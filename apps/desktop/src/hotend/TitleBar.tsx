// What Hotend puts into the host's title bar (DESIGN_SPEC 3.2, 3.3, 3.5): the project's
// name with its menu, the stage switch with its marks, and the printer chip.
import { ChevronDown, CircleCheck, CircleQuestionMark, CircleX, Copy, FileDown, FlaskConical, Printer, TriangleAlert, X } from "lucide-react";
import { useState, type ReactElement } from "react";
import { Link, useNavigate } from "react-router";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Popover, PopoverClose, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { Progress } from "@/components/ui/progress";
import { Spinner } from "@/components/ui/spinner";
import { useCore, useHost } from "@/host/core-context";
import { printTarget } from "@/host/print-target";
import { H } from "@/host/strings";
import { toApiError, type ApiError, type ExportedFile, type ExportFormat, type Project } from "@/lib/core";
import { cn } from "@/lib/utils";

import { AmsList, LinkedAms } from "./Ams";
import { ApiErrorCard, IconButton, PathText, SimTag, StatusIcon } from "./bits";
import { currentOf } from "./chats";
import { liveState } from "./printerLan";
import { useHotend, useVerdictInput } from "./context";
import { exportIssueOf, proofOf, type ExportIssue } from "./proof";
import { S } from "./strings";
import { stageMarks, type Mark, type Stage } from "./verdict";

const STAGES: Stage[] = ["design", "prepare", "print"];

function MarkIcon({ mark }: { mark: Mark }) {
  const common = { className: "size-3.5 shrink-0", strokeWidth: 1.75, "aria-hidden": true } as const;
  if (mark === "busy") return <Spinner className="size-3.5 text-app-text-2" />;
  if (mark === "problem") return <CircleX {...common} className={cn(common.className, "text-app-fail")} />;
  if (mark === "measure") return <CircleQuestionMark {...common} className={cn(common.className, "text-app-warn")} />;
  if (mark === "attention") return <TriangleAlert {...common} className={cn(common.className, "text-app-warn")} />;
  if (mark === "done") return <CircleCheck {...common} className={cn(common.className, "text-app-ok")} />;
  if (mark === "sim") return <FlaskConical {...common} className={cn(common.className, "text-app-sim")} />;
  return null;
}

/** The three stages in the centre of the title bar. A segment is never disabled. */
export function StageSwitch({ projectId, stage }: { projectId: string; stage: Stage }) {
  const input = useVerdictInput();
  const marks = stageMarks(input);
  const current = currentOf(input.project);
  const problems = current === null ? 0 : proofOf(input.results[current]).designProblems;
  const words = (name: Stage): string => {
    const mark = marks[name];
    if (mark === "none") return S.stages[name];
    const said =
      mark === "problem" ? (name === "design" && problems > 0 ? S.marks.problem(problems) : S.marks.problemPlain) : S.marks[mark];
    return `${S.stages[name]}, ${said}`;
  };
  return (
    <nav aria-label={S.stages.switch} className="flex items-center gap-0.5" data-testid="stage-switch">
      {STAGES.map((name) => (
        <Link
          key={name}
          to={`/hotend/p/${projectId}/${name}`}
          aria-label={words(name)}
          aria-current={stage === name ? "page" : undefined}
          data-testid={`stage-${name}`}
          data-mark={marks[name]}
          className={cn(
            "t-ui flex h-7 items-center gap-1.5 rounded-control border border-transparent px-3 text-app-text-2 hover:bg-app-hover hover:text-app-text",
            stage === name && "app-segment-on",
          )}
        >
          {S.stages[name]}
          <MarkIcon mark={marks[name]} />
        </Link>
      ))}
    </nav>
  );
}

const FORMATS: ExportFormat[] = ["step", "3mf", "stl"];

type ExportProps = {
  project: Pick<Project, "id" | "name">;
  /** The version whose files are exported: the shown chat's current one. */
  version: number;
  trigger: ReactElement;
  align?: "start" | "end";
  stepOnly?: boolean;
};

/** A direct CAD handoff from the verdict or proof never adds mesh formats. */
export function StepExport({ trigger }: { trigger: ReactElement }) {
  const project = useHotend((state) => state.project?.project);
  const version = useHotend((state) => currentOf(state.project));
  if (!project || version === null) return null;
  return <ExportPopover project={project} version={version} trigger={trigger} stepOnly />;
}

/** Export files…: the formats, then a folder. The trigger is the caller's. */
export function ExportPopover(props: ExportProps) {
  const { project, version } = props;
  const result = useHotend((state) => state.project?.project.id === project.id ? state.results[version] : undefined);
  const issue = result ? exportIssueOf(result.checks) : undefined;
  if (props.stepOnly && !issue?.viewingOnly) return null;
  // Selections and saved file names must never carry over to another version.
  return <ExportOptions key={`${project.id}:${version}`} {...props} fromProject={issue} />;
}

function ExportOptions({ project, version, trigger, align = "start", stepOnly, fromProject }: ExportProps & { fromProject?: ExportIssue | null }) {
  const client = useCore();
  const [open, setOpen] = useState(false);
  const [fromHome, setFromHome] = useState<ExportIssue | null>(null);
  const [reading, setReading] = useState(false);
  const issue = fromProject === undefined ? fromHome : fromProject;
  const [selection, setSelection] = useState<ExportFormat[] | null>(null);
  const formats: ExportFormat[] = stepOnly ? ["step"] : selection ?? (issue?.viewingOnly ? ["step"] : ["step", "3mf"]);
  const justStep = formats.length === 1 && formats[0] === "step";
  const [busy, setBusy] = useState(false);
  const [files, setFiles] = useState<{ folder: string; files: ExportedFile[] } | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [copied, setCopied] = useState(false);

  // Home keeps only a card summary. Read the requested version on demand.
  // If no report is available the normal menu still verifies the chosen CAD files at export.
  const toggle = (next: boolean) => {
    setOpen(next);
    if (!next || reading || fromProject !== undefined) return;
    setReading(true);
    void client.version_get(project.id, version).then(
      (detail) => setFromHome(exportIssueOf(detail.result.checks)),
      () => setFromHome(null),
    ).finally(() => setReading(false));
  };

  const run = async () => {
    setError(null);
    setFiles(null);
    setCopied(false);
    setBusy(true);
    try {
      const folder = await client.folder_pick(S.project.exportFolderTitle);
      if (folder === null) return;
      setFiles({ folder, files: await client.export_run(project.id, version, formats, null, folder) });
    } catch (thrown) {
      setError(toApiError(thrown));
    } finally {
      setBusy(false);
    }
  };

  return (
    // The keyboard stays in the open popover: Tab walks its controls, Esc closes it and the
    // focus goes back to what opened it.
    <Popover open={open} onOpenChange={toggle} modal="trap-focus">
      <PopoverTrigger render={trigger} />
      <PopoverContent align={align} className="max-h-[var(--available-height)] w-[320px] space-y-3 overflow-y-auto" data-testid="export">
        <div className="flex items-center justify-between gap-2">
          <PopoverTitle className="t-ui-strong">{S.project.exportTitle}</PopoverTitle>
          <PopoverClose
            render={
              <IconButton label={S.project.exportClose} className="-my-1 -mr-1" data-testid="export-close">
                <X strokeWidth={1.5} />
              </IconButton>
            }
          />
        </div>
        {issue?.viewingOnly ? (
          <div className="space-y-1" data-testid="export-step-status">
            <p className="t-ui-strong">{S.proof.viewing[issue.viewingOnly]}</p>
            <p className="t-caption text-app-text-2">{S.proof.stepScope}</p>
          </div>
        ) : null}
        {stepOnly ? null : (
          <div className="space-y-1">
            {FORMATS.map((format) => (
              <label key={format} className="flex min-h-7 items-center gap-2">
                <Checkbox
                  disabled={busy || reading}
                  checked={formats.includes(format)}
                  onCheckedChange={(checked) => {
                    setSelection(checked ? [...formats, format] : formats.filter((other) => other !== format));
                    setFiles(null);
                    setError(null);
                  }}
                />
                <span className="t-ui">{S.project.formats[format]}</span>
                <span className="t-caption text-app-text-2">{S.project.formatNotes[format]}</span>
              </label>
            ))}
          </div>
        )}
        {issue ? (
          <p className="t-ui flex items-start gap-2" role="note" data-testid="export-differs">
            <StatusIcon kind="problem" className="mt-px" />
            <span className="min-w-0 break-words">{issue.message}</span>
          </p>
        ) : null}
        {justStep ? <p className="t-caption text-app-text-2">{S.project.stepRecheck}</p> : null}
        <p className="t-caption text-app-text-2">{S.project.exportNames}</p>
        <Button variant="outline" size="sm" disabled={busy || reading || formats.length === 0} onClick={() => void run()} data-testid="export-go">
          {busy || reading ? <Spinner /> : <FileDown strokeWidth={1.5} />}
          {busy ? S.project.exporting : justStep ? S.project.exportStepGo : S.project.exportGo}
        </Button>
        {error ? <ApiErrorCard error={error} /> : null}
        {files ? (
          <div className="space-y-1.5" role="status" data-testid="exported">
            <p className="t-ui">{S.project.exported(files.files.length)}</p>
            {/* Which files: by their names, not only how many. */}
            <ul className="t-mono text-app-text" data-testid="exported-files">
              {files.files.map((file) => (
                <li key={file.path} className="[overflow-wrap:anywhere]">
                  {file.path.split(/[\\/]/).pop()}
                </li>
              ))}
            </ul>
            <PathText path={files.folder} />
            <Button
              variant="ghost"
              size="sm"
              className="-ml-2 text-app-accent"
              onClick={() => {
                void navigator.clipboard.writeText(files.folder).then(
                  () => {
                    setCopied(true);
                  },
                  () => undefined,
                );
              }}
            >
              <Copy strokeWidth={1.5} />
              {copied ? S.project.copied : S.project.copyPath}
            </Button>
          </div>
        ) : null}
      </PopoverContent>
    </Popover>
  );
}

/** The project's name; its menu exports the files of the current version. */
export function ProjectMenu() {
  const project = useHotend((state) => state.project?.project ?? null);
  const version = useHotend((state) => currentOf(state.project));
  if (!project) return null;
  if (version === null) {
    return (
      <span className="t-heading min-w-0 truncate px-2 text-app-text" data-testid="project-name" title={project.name}>
        {project.name}
      </span>
    );
  }
  return (
    <ExportPopover
      project={project}
      version={version}
      trigger={
        // A long name gives way to the stage switch: it is cut, and the full name is its title.
        <Button
          variant="ghost"
          size="sm"
          className="max-w-full min-w-0 shrink gap-1 px-2"
          data-testid="project-name"
          title={project.name}
          aria-label={`${S.titlebar.projectMenu}: ${project.name}. ${S.project.export}`}
        >
          <span className="t-heading truncate">{project.name}</span>
          <ChevronDown className="size-3.5 shrink-0 text-app-text-2" strokeWidth={1.5} aria-hidden />
        </Button>
      }
    />
  );
}

/** The printer in the title bar, always with its "Simulated" tag (rule 3.5). */
export function PrinterChip() {
  const navigate = useNavigate();
  const printer = useHotend((state) => state.printers?.[0] ?? null);
  const live = useHotend((state) => state.live);
  const projects = useHotend((state) => state.projects);
  const open = useHotend((state) => state.project?.project ?? null);
  const lan = useHotend((state) => state.printerLan);
  const target = printTarget(useHost((state) => state.settings?.printer_id));
  const job = Object.values(live)[0] ?? null;
  if (target.sliceOnly && !job) {
    return (
      <Button variant="ghost" size="sm" onClick={() => void navigate("/settings/slicer")} title={H.printer.sliceNote}>
        <Printer className="size-[18px] text-app-text-2" strokeWidth={1.5} aria-hidden />
        {target.short} · {H.printer.sliceOnly}
      </Button>
    );
  }
  if (!printer) return null;
  // A linked printer is shown as itself: its own state, no Simulated tag. A simulated print
  // keeps its own words wherever it runs.
  const real = lan?.linked ? liveState(lan) : null;
  const percent = job?.detail.progress_percent ?? real?.percent ?? null;
  const simulated = real === null && printer.simulated;
  const projectName =
    job === null ? null : job.project_id === open?.id ? open.name : (projects?.find((project) => project.id === job.project_id)?.name ?? null);
  return (
    <Popover>
      <PopoverTrigger
        render={
          <Button variant="ghost" size="sm" className="shrink-0 gap-1.5 px-2" data-testid="printer-chip" aria-label={`${S.chip.open}: ${S.chip.name}${simulated ? `, ${S.printerTag}` : ""}${job ? `, ${S.chip.printing(percent)}` : real ? `, ${real.line}` : ""}`}>
            {/* The flask is the tag's alone: the chip's own icon is a printer. */}
            <Printer className="size-[18px] text-app-text-2" strokeWidth={1.5} aria-hidden />
            <span className="t-ui">{S.chip.name}</span>
            {simulated ? <SimTag /> : null}
            {job || real?.percent != null ? <span className="t-caption num text-app-text-2">{percent === null ? "" : `${percent} %`}</span> : null}
          </Button>
        }
      />
      <PopoverContent align="end" className="w-[300px] space-y-2">
        <PopoverTitle className="t-ui-strong">{real ? S.chip.name : printer.name}</PopoverTitle>
        {job || !simulated ? null : <p className="t-ui text-app-text-2">{S.chip.nothing}</p>}
        {real && lan ? (
          <div className="space-y-1" data-testid="chip-real">
            <p className="t-ui num">{real.line}</p>
            {real.problems.map((problem) => (
              <p key={problem} className="t-ui text-app-text-2">
                {problem}
              </p>
            ))}
            <p className="t-caption text-app-text-2">{S.chip.fromPrinter}</p>
            <LinkedAms lan={lan} />
          </div>
        ) : null}
        {job ? (
          <div className="space-y-2 pt-1">
            <p className="t-ui num">{S.chip.line(percent, job.detail.remaining_minutes)}</p>
            <Progress value={percent} label={S.print.progress} />
            {job.detail.simulated ? (
              <p className="t-caption text-app-sim" data-testid="chip-sim-note">
                {S.chip.simulatedJob}
              </p>
            ) : null}
            {projectName ? <p className="t-caption text-app-text-2">{projectName}</p> : null}
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                void navigate(`/hotend/p/${job.project_id}/print`);
              }}
            >
              {S.chip.go}
            </Button>
          </div>
        ) : real ? null : (
          <p className="t-ui">{S.chip.idle}</p>
        )}
        {/* The simulated printer's spools: never beside a linked printer. */}
        {real === null && printer.state.ams.length > 0 ? (
          <>
            <hr className="border-app-line" />
            <AmsList units={printer.state.ams} />
          </>
        ) : null}
      </PopoverContent>
    </Popover>
  );
}
