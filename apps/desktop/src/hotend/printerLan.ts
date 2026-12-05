// A linked printer as the window shows it (PROTOCOL "Printer status (read-only)"): the
// core's setup says whether it is linked, the printer_link events say how the supervised
// connection goes, and the printer events carry its own reports. Everything the printer says
// is shown as one clipped, cleaned line, in quotes where it is the printer's own words.
import type { LanPrinterStatus, PrinterLink } from "@/lib/core";

import { plainLine } from "./format";
import { S } from "./strings";

/** What the window knows of the printer on the local network. */
export type PrinterLanView = {
  linked: boolean;
  link: PrinterLink | null;
  latest: LanPrinterStatus | null;
};

/** The live state of a linked printer in plain lines: the state, and its problems quoted. */
export function liveState(lan: PrinterLanView): { line: string; problems: string[]; percent: number | null } {
  const { link, latest } = lan;
  if (link !== null && (link.state === "not_connected" || link.state === "stopped")) {
    return { line: S.chip.notConnected(plainLine(link.reason ?? "", 200)), problems: [], percent: null };
  }
  if (latest === null || !latest.connected) return { line: S.chip.connecting, problems: [], percent: null };
  const state = latest.state;
  const problems = state.problems.map((problem) => S.chip.problem(plainLine(problem.meaning ?? problem.message, 160)));
  if (state.phase === "printing" || state.phase === "paused") {
    return { line: S.chip.line(state.progress_percent, state.remaining_minutes), problems, percent: state.progress_percent };
  }
  if (state.phase === "finished") return { line: S.chip.finished, problems, percent: null };
  if (state.phase === "failed") return { line: S.chip.failed, problems, percent: null };
  return { line: S.chip.idle, problems, percent: null };
}
