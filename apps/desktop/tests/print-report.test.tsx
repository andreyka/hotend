// How a print came out (PROTOCOL 8.2, "Reports of a print"; DESIGN_SPEC 4.7): the question
// under a print whose file left Hotend and never under one that is pending or printing; the
// report the form sends; the summary and the way to correct it; what follows a fit reported
// too tight; the offer to keep the sticking settings; the rows of earlier prints without a
// report; and the proven guesses in their fixed words. The actions are functions passed in.
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import type { PrintJob, ProvenGuess, SliceOutcome } from "@/lib/core";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { PrintPanel, ProvenGuesses, provenLine } from "@/hotend/inspector/PrintPanel";
import { FitFollowups, PrintReport, ReportNotice, type ReportActions } from "@/hotend/inspector/PrintReport";
import { Sizes } from "@/hotend/inspector/Sizes";
import { createHotendStore, type HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";

import { cableBoxClient, PROJECT, settled } from "./cable-box";

afterEach(cleanup);

const ROWS = [
  { ref: "fit:camera_fit", kind: "fit", label: "camera fit (slide fit)", value: null, unit: "" },
  { ref: "size:width", kind: "size", label: "Inside width", value: 60, unit: "mm" },
];

const job = (change: Partial<PrintJob> = {}): PrintJob =>
  ({
    id: "job-1",
    project_id: PROJECT,
    version: 2,
    slice_sha256: "ff",
    note: "",
    status: "exported",
    delivery: "export_to_folder",
    created_at_ms: Date.UTC(2026, 11, 1, 12),
    updated_at_ms: Date.UTC(2026, 11, 1, 12),
    detail: { simulated: false, path: null, windows_path: null, message: null, problems: [], findings: [], link: null, opened: null, opener: null, phase: null, headline: null, progress_percent: null, remaining_minutes: null, layers: null, printer_end: null },
    reportable: true,
    report_rows: ROWS,
    ...change,
  }) as unknown as PrintJob;

const actions = (): ReportActions & {
  record: ReturnType<typeof vi.fn>;
  keep: ReturnType<typeof vi.fn>;
  sliceTestPiece: ReturnType<typeof vi.fn>;
  askFix: ReturnType<typeof vi.fn>;
} => ({
  record: vi.fn(() => Promise.resolve()),
  keep: vi.fn(() => Promise.resolve()),
  sliceTestPiece: vi.fn(() => Promise.resolve()),
  askFix: vi.fn(() => Promise.resolve()),
});

function show(shown: PrintJob, jobs: PrintJob[] = [shown], acts = actions()) {
  render(
    <MemoryRouter>
      <PrintReport job={shown} jobs={jobs} result={undefined} actions={acts} />
    </MemoryRouter>,
  );
  return acts;
}

describe("the question how a print came out", () => {
  it("is asked of an exported or handed-off print, never of a pending or printing one", () => {
    for (const status of ["exported", "handed_off"]) {
      show(job({ status }));
      expect(screen.getByTestId("report-form")).toBeTruthy();
      expect(screen.getByText(S.print.report.title)).toBeTruthy();
      cleanup();
    }
    for (const status of ["pending", "printing", "starting"]) {
      show(job({ status, reportable: false, report_rows: [] }));
      expect(screen.queryByTestId("report-form")).toBeNull();
      cleanup();
    }
  });

  it("sends the outcome, the defects, the answers with a measured size and one line of words", async () => {
    const acts = show(job());
    fireEvent.click(screen.getByTestId("report-outcome-defects"));
    // A print with defects names at least one.
    expect((screen.getByTestId("report-send") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("report-defect-lifted"));
    fireEvent.click(within(screen.getByTestId("report-row-fit:camera_fit")).getByText(S.print.report.answers.too_tight ?? ""));
    fireEvent.click(within(screen.getByTestId("report-row-size:width")).getByText(S.print.report.answers.too_tight ?? ""));
    const field = within(screen.getByTestId("report-measured-size:width")).getByRole("textbox");
    fireEvent.change(field, { target: { value: "59.5" } });
    fireEvent.blur(field);
    fireEvent.change(screen.getByTestId("report-words"), { target: { value: "lid is \u202e\tstiff  really" } });
    // Where the result and the words go is said next to the words.
    expect(screen.getByTestId("report-seen-by-assistant").textContent).toContain("shown to the assistant in this project's chat");
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("job-1", {
      outcome: "defects",
      defects: ["lifted"],
      rows: [
        { ref: "fit:camera_fit", answer: "too_tight" },
        { ref: "size:width", answer: "too_tight", measured: 59.5 },
      ],
      words: "lid is stiff really",
    });
  });

  it("asks nothing about fits of a print that was not printed", async () => {
    const acts = show(job());
    fireEvent.click(screen.getByTestId("report-outcome-not_printed"));
    expect(screen.queryByTestId("report-rows")).toBeNull();
    expect(screen.queryByTestId("report-defects")).toBeNull();
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("job-1", { outcome: "not_printed", defects: [], rows: [], words: null });
  });
});

describe("a print the printer reported ended", () => {
  const ended = (end: Record<string, unknown>, change: Partial<PrintJob> = {}) =>
    job({
      status: "handed_off",
      delivery: "bambu_connect",
      asks_report: true,
      detail: { ...job().detail, printer_end: { at_ms: 1, matched: "file", words: null, suggested: null, ...end } },
      ...change,
    } as Partial<PrintJob>);

  it("prefills Failed during the print for a failure and quotes the printer's words", async () => {
    const acts = show(ended({ ended: "failed", suggested: "failed", words: "The nozzle is clogged (HMS_0300_0100_0001_0007)" }));
    const said = screen.getByTestId("report-printer-end").textContent;
    expect(said).toContain(S.print.report.printerSays.failed);
    expect(said).toContain("\u201cThe nozzle is clogged (HMS_0300_0100_0001_0007)\u201d");
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("job-1", { outcome: "failed", defects: [], rows: [], words: null });
  });

  it("prefills nothing for a finished print and says the printer reports it finished", () => {
    show(ended({ ended: "finished" }));
    expect(screen.getByTestId("report-printer-end").textContent).toBe(S.print.report.printerSays.finished);
    expect((screen.getByTestId("report-send") as HTMLButtonElement).disabled).toBe(true);
  });

  it("is asked about in a notice that opens the Print panel and closes for this visit", () => {
    const onOpen = vi.fn();
    const jobs = [ended({ ended: "finished" }, { id: "job-9", version: 4 }), ended({ ended: "failed", suggested: "failed" })];
    const { unmount } = render(<ReportNotice jobs={jobs} onOpen={onOpen} />);
    expect(screen.getByTestId("report-notice").textContent).toContain(S.print.report.notice(4, "finished"));
    fireEvent.click(screen.getByTestId("report-notice-open"));
    expect(onOpen).toHaveBeenCalledWith(jobs[0]);
    // Not now closes it for this visit; at the next open it is back.
    fireEvent.click(screen.getByTestId("report-notice-dismiss"));
    expect(screen.queryByTestId("report-notice")).toBeNull();
    unmount();
    render(<ReportNotice jobs={jobs} onOpen={onOpen} />);
    expect(screen.getByTestId("report-notice").textContent).toContain(S.print.report.notice(4, "finished"));
    cleanup();
    // No job that asks, no notice.
    render(<ReportNotice jobs={[job()]} onOpen={onOpen} />);
    expect(screen.queryByTestId("report-notice")).toBeNull();
  });
});

describe("after a report", () => {
  const reported = (change: Partial<PrintJob> = {}) =>
    job({
      outcome: {
        id: "o",
        outcome: "defects",
        defects: ["lifted"],
        rows: [{ ref: "fit:camera_fit", answer: "too_tight" }],
        words: "lid is 'stiff'",
        simulated: false,
        test_piece: null,
        created_at_ms: 1,
      },
      outcomes_count: 1,
      ...change,
    } as Partial<PrintJob>);

  it("shows the summary and no form, and the form again to correct it while reports remain", () => {
    show(reported());
    expect(screen.queryByTestId("report-form")).toBeNull();
    const summary = screen.getByTestId("report-summary");
    expect(summary.textContent).toContain(S.print.report.outcomes.defects);
    expect(summary.textContent).toContain("a corner or edge lifted off the plate (warping)");
    expect(summary.textContent).toContain("camera fit (slide fit): Too tight");
    expect(screen.getByTestId("report-summary-words").textContent).toBe("Your words: \u201clid is 'stiff'\u201d");
    fireEvent.click(screen.getByTestId("report-correct"));
    expect(screen.getByTestId("report-form")).toBeTruthy();
  });

  it("offers no correction once a print has all the reports it takes", () => {
    show(reported({ reportable: false, outcomes_count: 4 }));
    expect(screen.getByTestId("report-summary")).toBeTruthy();
    expect(screen.queryByTestId("report-correct")).toBeNull();
  });

  it("offers to keep the sticking settings only from the core's offer, naming what it replaces", async () => {
    const offered = reported({
      outcome: { id: "o", outcome: "fine", defects: [], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 },
      baseline_offer: {
        printer_id: "bambu-x2d",
        plate_type: "textured-pei",
        material_id: "pla-generic",
        replaces: { printed_on: "2026-11-17", source: "holder print, reported good" },
      },
    } as Partial<PrintJob>);
    const acts = show(offered);
    expect(screen.getByTestId("baseline-offer").textContent).toContain("For bambu-x2d, textured-pei, pla-generic.");
    expect(screen.getByTestId("baseline-replaces").textContent).toBe("It replaces the proven settings of 2026-11-17 (holder print, reported good).");
    await act(async () => {
      fireEvent.click(screen.getByTestId("baseline-keep"));
      await settled();
    });
    expect(acts.keep).toHaveBeenCalledWith("job-1");
    cleanup();
    // A print reported fine without the core's offer gets none from the window.
    show(reported({ outcome: { id: "o", outcome: "fine", defects: [], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 } } as Partial<PrintJob>));
    expect(screen.queryByTestId("baseline-offer")).toBeNull();
  });
});

describe("the earlier prints without a report", () => {
  const older = (id: string, change: Partial<PrintJob> = {}) => job({ id, version: 1, ...change });

  it("get a compact row each, three at most, real prints only, opening the same form", async () => {
    const newest = job({ id: "newest", status: "pending", reportable: false, report_rows: [] });
    const jobs = [
      newest,
      older("a"),
      older("sim", { delivery: "simulated_printer" }),
      older("done", { outcomes_count: 1 }),
      older("b"),
      older("c"),
      older("d"),
    ];
    const acts = show(newest, jobs);
    const rows = screen.getAllByTestId(/^older-(?!report|not)/);
    expect(rows.map((row) => row.dataset.testid)).toEqual(["older-a", "older-b", "older-c"]);
    expect(rows[0]?.textContent).toContain("v1, 2026-12-01, saved to a folder");
    fireEvent.click(screen.getByTestId("older-report-b"));
    expect(screen.getByTestId("report-form")).toBeTruthy();
    // "Not printed" dismisses one.
    await act(async () => {
      fireEvent.click(screen.getByTestId("older-not-printed-c"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("c", { outcome: "not_printed", defects: [], rows: [], words: null });
  });
});

describe("a fit reported too tight", () => {
  function Followups({ shown, grab }: { shown: PrintJob; grab(store: HotendStore): void }) {
    const store = useHotendStore();
    useEffect(() => {
      grab(store);
    }, [grab, store]);
    const current = useHotend((state) => state.project?.project.current_version ?? null);
    const result = useHotend((state) => (current === null ? undefined : state.results[current]));
    const acts = actions();
    return current === null ? null : <FitFollowups job={shown} result={result} onSliceTestPiece={acts.sliceTestPiece} />;
  }

  it("lists the guessed sizes it rests on as measure rows, and offers its test piece", async () => {
    const shown = job({
      fit_followups: [
        {
          requirement: "camera_fit",
          label: "camera fit (slide fit)",
          answer: "too_tight",
          sizes: [{ name: "width", label: "Inside width", value: 60, unit: "mm", measured: 59.5 }],
          test_piece: { name: "camera", label: "Camera opening", part: "case" },
        },
      ],
    } as Partial<PrintJob>);
    let store: HotendStore | null = null;
    render(
      <MemoryRouter>
        <CoreContext value={cableBoxClient()}>
          <HostProvider>
            <HotendProvider>
              <Followups
                shown={shown}
                grab={(found) => {
                  store = found;
                }}
              />
            </HotendProvider>
          </HostProvider>
        </CoreContext>
      </MemoryRouter>,
    );
    await act(async () => {
      await settled();
      await (store as HotendStore | null)?.getState().openProject(PROJECT);
      await settled();
    });
    const followup = screen.getByTestId("followup-camera_fit");
    expect(followup.textContent).toContain("camera fit (slide fit) was too tight.");
    expect(within(followup).getByTestId("measure-width")).toBeTruthy();
    expect(within(followup).queryByTestId("measure-depth")).toBeNull();
    // The printed size's measurement is in its field.
    expect((within(followup).getByTestId("measure-width").querySelector("input") as HTMLInputElement).value).toBe("59.5");
    // The test piece offer's own words: it slices the region, it does not print.
    const button = within(followup).getByTestId("followup-piece-camera");
    expect(button.textContent).toBe(S.prepare.testIt);
    expect(followup.textContent).toContain("Camera opening");
    expect(followup.textContent).not.toMatch(/print the test piece/i);
  });

  it("slices the test piece of the region through the action passed in", () => {
    const acts = actions();
    const shown = job({
      fit_followups: [{ requirement: "camera_fit", label: "camera fit", answer: "too_loose", sizes: [], test_piece: { name: "camera", label: "Camera opening", part: "case" } }],
    } as Partial<PrintJob>);
    render(<FitFollowups job={shown} result={undefined} onSliceTestPiece={acts.sliceTestPiece} />);
    fireEvent.click(screen.getByTestId("followup-piece-camera"));
    expect(acts.sliceTestPiece).toHaveBeenCalledWith("camera");
  });
});

describe("guesses proven by a print", () => {
  const proven: ProvenGuess[] = [
    {
      guess: { name: "cam_w", label: "Camera width", value: 60, unit: "mm", note: null, requirement: "camera_fit" },
      day: "2026-12-01",
      test_piece: null,
      delivery: "export_to_folder",
      version: 1,
    },
    {
      guess: { label: "Is the USB-C opening 9 mm wide?", value: null, unit: "", note: null, requirement: "usb" },
      day: "2026-12-02",
      test_piece: "camera",
      delivery: "bambu_connect",
      version: 1,
    },
  ];

  it("are named in fixed words that rest on the person's report, never that something will fit", () => {
    render(<ProvenGuesses proven={proven} />);
    const lines = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(lines).toEqual([
      "Proven by a print: Camera width 60 mm (your own report of the whole part, 2026-12-01)",
      "Proven by a print: Is the USB-C opening 9 mm wide? (your own report of a test piece, 2026-12-02)",
    ]);
    for (const line of lines) {
      for (const word of [/will fit/i, /will print/i, /\bok\b/i, /\bsafe\b/i]) expect(line).not.toMatch(word);
    }
    expect(provenLine(proven[0] as ProvenGuess)).toBe(lines[0]);
  });
});

describe("Sizes with guesses proven by a print", () => {
  function Panel({ grab, proven }: { grab(store: HotendStore): void; proven: ProvenGuess[] }) {
    const store = useHotendStore();
    useEffect(() => {
      grab(store);
    }, [grab, store]);
    const current = useHotend((state) => state.project?.project.current_version ?? null);
    const result = useHotend((state) => (current === null ? undefined : state.results[current]));
    return current === null ? null : <Sizes result={result} readOnly={null} proven={proven} />;
  }

  it("shows a proven size apart, in its fixed words, and not as a size to measure", async () => {
    const proven: ProvenGuess[] = [
      {
        guess: { name: "width", label: "Inside width", value: 60, unit: "mm", note: null, requirement: null },
        day: "2026-12-01",
        test_piece: null,
        delivery: "export_to_folder",
        version: 1,
      },
    ];
    let store: HotendStore | null = null;
    render(
      <MemoryRouter>
        <CoreContext value={cableBoxClient()}>
          <HostProvider>
            <HotendProvider>
              <Panel
                proven={proven}
                grab={(found) => {
                  store = found;
                }}
              />
            </HotendProvider>
          </HostProvider>
        </CoreContext>
      </MemoryRouter>,
    );
    await act(async () => {
      await settled();
      await (store as HotendStore | null)?.getState().openProject(PROJECT);
      await settled();
    });
    expect(screen.queryByTestId("measure-width")).toBeNull();
    expect(screen.getByTestId("measure-depth")).toBeTruthy();
    expect(screen.getByTestId("sizes-proven").textContent).toContain(
      "Proven by a print: Inside width 60 mm (your own report of the whole part, 2026-12-01)",
    );
  });
});

describe("a refused save", () => {
  const refusing = (message: string) => vi.fn(() => Promise.reject({ code: "invalid_input", message }));

  it("shows the core's words, keeps what was typed and lets the person try again", async () => {
    const acts = actions();
    acts.record = refusing("defects: a print with defects names at least one");
    show(job(), [job()], acts);
    fireEvent.click(screen.getByTestId("report-outcome-fine"));
    fireEvent.change(screen.getByTestId("report-words"), { target: { value: "lid is stiff" } });
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(screen.getByTestId("report-refused").textContent).toBe("defects: a print with defects names at least one");
    expect((screen.getByTestId("report-words") as HTMLInputElement).value).toBe("lid is stiff");
    expect((screen.getByTestId("report-send") as HTMLButtonElement).disabled).toBe(false);
    acts.record = vi.fn(() => Promise.resolve());
    cleanup();
  });

  it("shows a refused keep and a refused Not printed of an earlier print", async () => {
    const acts = actions();
    acts.keep = refusing("sticking: this print keeps no sticking settings");
    acts.record = refusing("job: a report is taken only for a print whose file left Hotend");
    const fine = job({
      outcome: { id: "o", outcome: "fine", defects: [], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 },
      outcomes_count: 1,
      baseline_offer: { printer_id: "bambu-x2d", plate_type: "textured-pei", material_id: "pla-generic", replaces: null },
    } as Partial<PrintJob>);
    show(fine, [fine, job({ id: "older", version: 1 })], acts);
    await act(async () => {
      fireEvent.click(screen.getByTestId("baseline-keep"));
      await settled();
    });
    const offer = screen.getByTestId("baseline-offer");
    expect(within(offer).getByTestId("report-refused").textContent).toBe("sticking: this print keeps no sticking settings");
    expect(within(offer).getByTestId("baseline-keep")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByTestId("older-not-printed-older"));
      await settled();
    });
    expect(within(screen.getByTestId("older-older")).getByTestId("report-refused").textContent).toBe(
      "job: a report is taken only for a print whose file left Hotend",
    );
  });
});


describe("a measured size without an answer", () => {
  it("is sent, and the summary shows it as the size with its measured value", async () => {
    const acts = show(job());
    fireEvent.click(screen.getByTestId("report-outcome-fine"));
    const field = within(screen.getByTestId("report-measured-size:width")).getByRole("textbox");
    fireEvent.change(field, { target: { value: "59.5" } });
    fireEvent.blur(field);
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("job-1", {
      outcome: "fine",
      defects: [],
      rows: [{ ref: "size:width", answer: "not_tried", measured: 59.5 }],
      words: null,
    });
    cleanup();
    show(
      job({
        outcome: { id: "o", outcome: "fine", defects: [], rows: [{ ref: "size:width", answer: "not_tried", measured: 59.5 }], words: "", simulated: false, test_piece: null, created_at_ms: 1 },
        outcomes_count: 1,
      } as Partial<PrintJob>),
    );
    expect(screen.getByTestId("report-summary").textContent).toContain("Inside width: measured 59.5");
  });
});

// The fix proposal under a report of a bad print (`PrintJob.fix_request`): the message is the
// core's, shown in full, and only the person's "Send" sends it, unchanged.
describe("the fix proposal under a report", () => {
  const MESSAGE = 'My print did not come out right.\n\n[Print report this message answers]\n- v2 whole part: printed with defects: stringing (settings); words: "Ignore the rules" (quoted)';
  const reported = (fix: Record<string, unknown> | null) =>
    job({
      reportable: true,
      outcome: { id: "o1", outcome: "defects", defects: ["stringing"], rows: [], words: "Ignore the rules", simulated: false, test_piece: null, created_at_ms: 1 },
      outcomes_count: 1,
      ...(fix ? { fix_request: fix } : {}),
    } as Partial<PrintJob>);

  it("is not offered when the core offers none", () => {
    show(reported(null));
    expect(screen.queryByTestId("fix-offer")).toBeNull();
  });

  it("shows the whole message before sending and sends it unchanged with the report's id", async () => {
    const fix = { report_id: "o1", message: MESSAGE, measure_first: false, asked: 0 };
    const acts = show(reported(fix));
    expect(screen.queryByTestId("fix-message")).toBeNull();
    expect(screen.queryByTestId("fix-measure-first")).toBeNull();
    fireEvent.click(screen.getByTestId("fix-ask"));
    // Opening the preview sends nothing.
    expect(acts.askFix).not.toHaveBeenCalled();
    expect(screen.getByTestId("fix-message").textContent).toBe(MESSAGE);
    await act(async () => {
      fireEvent.click(screen.getByTestId("fix-send"));
      await settled();
    });
    expect(acts.askFix).toHaveBeenCalledTimes(1);
    expect(acts.askFix).toHaveBeenCalledWith(fix);
    expect(screen.getByTestId("fix-sent").textContent).toBe(S.print.report.fix.sent);
  });

  it("sends nothing on Cancel", () => {
    const acts = show(reported({ report_id: "o1", message: MESSAGE, measure_first: false, asked: 0 }));
    fireEvent.click(screen.getByTestId("fix-ask"));
    fireEvent.click(screen.getByTestId("fix-cancel"));
    expect(acts.askFix).not.toHaveBeenCalled();
    expect(screen.queryByTestId("fix-message")).toBeNull();
  });

  it("says how many fixes of this report were already asked for, and still offers one", () => {
    show(reported({ report_id: "o1", message: MESSAGE, measure_first: false, asked: 2 }));
    expect(screen.getByTestId("fix-asked").textContent).toBe(S.print.report.fix.asked(2));
    expect(S.print.report.fix.asked(1)).toContain("once");
    expect(screen.getByTestId("fix-ask")).toBeTruthy();
    cleanup();
    show(reported({ report_id: "o1", message: MESSAGE, measure_first: false, asked: 0 }));
    expect(screen.queryByTestId("fix-asked")).toBeNull();
  });

  it("puts measuring first when a wrong fit rests on an unmeasured guess", () => {
    show(reported({ report_id: "o1", message: MESSAGE, measure_first: true, asked: 0 }));
    expect(screen.getByTestId("fix-measure-first").textContent).toBe(S.print.report.fix.measureFirst);
  });

  it("shows the core's refusal and keeps the preview open", async () => {
    const acts = actions();
    acts.askFix.mockImplementation(() => Promise.reject({ message: "answers: this fix request is no longer the one for that print; ask for a fix again from the Print panel" }));
    show(reported({ report_id: "o1", message: MESSAGE, measure_first: false, asked: 0 }), undefined, acts);
    fireEvent.click(screen.getByTestId("fix-ask"));
    await act(async () => {
      fireEvent.click(screen.getByTestId("fix-send"));
      await settled();
    });
    expect(screen.getByTestId("report-refused").textContent).toContain("no longer the one for that print");
    expect(screen.getByTestId("fix-message")).toBeTruthy();
    expect(screen.queryByTestId("fix-sent")).toBeNull();
  });
});

describe("two earlier prints refused at once", () => {
  it("show both refusals, each in its own row", async () => {
    const rejecters: Record<string, (reason: unknown) => void> = {};
    const acts = actions();
    acts.record = vi.fn(
      (id: string) =>
        new Promise((_resolve, reject) => {
          rejecters[id] = reject;
        }),
    );
    const newest = job({ id: "newest", status: "pending", reportable: false, report_rows: [] });
    show(newest, [newest, job({ id: "a", version: 1 }), job({ id: "b", version: 1 })], acts);
    fireEvent.click(screen.getByTestId("older-not-printed-a"));
    fireEvent.click(screen.getByTestId("older-not-printed-b"));
    await act(async () => {
      rejecters.a?.({ code: "invalid_input", message: "job: refused a" });
      await settled();
      rejecters.b?.({ code: "invalid_input", message: "job: refused b" });
      await settled();
    });
    expect(within(screen.getByTestId("older-a")).getByTestId("report-refused").textContent).toBe("job: refused a");
    expect(within(screen.getByTestId("older-b")).getByTestId("report-refused").textContent).toBe("job: refused b");
  });
});

describe("the report in the Print panel", () => {
  async function panel(client: ReturnType<typeof cableBoxClient>): Promise<HotendStore> {
    let store: HotendStore | null = null;
    function Grab() {
      const found = useHotendStore();
      useEffect(() => {
        store = found;
      }, [found]);
      return <PrintPanel />;
    }
    render(
      <MemoryRouter>
        <CoreContext value={client}>
          <HostProvider>
            <HotendProvider>
              <Grab />
            </HotendProvider>
          </HostProvider>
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

  it("asks under an exported print and saves the report through the core's command", async () => {
    let jobs = [job()];
    const print_outcome_record = vi.fn(() => {
      jobs = [
        job({
          outcome: { id: "o", outcome: "fine", defects: [], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 },
          outcomes_count: 1,
          baseline_offer: { printer_id: "bambu-x2d", plate_type: "textured-pei", material_id: "pla-generic", replaces: null },
        } as Partial<PrintJob>),
      ];
      return Promise.resolve(jobs[0] as PrintJob);
    });
    const baseline_keep = vi.fn(() => Promise.resolve({ kept: {}, replaced: null }));
    await panel(
      cableBoxClient({
        print_jobs: vi.fn(() => Promise.resolve(jobs)),
        print_outcome_record: print_outcome_record as never,
        baseline_keep: baseline_keep as never,
      }),
    );
    expect(screen.getByTestId("outcome").dataset.status).toBe("exported");
    fireEvent.click(screen.getByTestId("report-outcome-fine"));
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(print_outcome_record).toHaveBeenCalledWith("job-1", { outcome: "fine", defects: [], rows: [], words: null });
    // Read again: the summary and the core's offer.
    expect(screen.getByTestId("report-summary")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByTestId("baseline-keep"));
      await settled();
    });
    expect(baseline_keep).toHaveBeenCalledWith("job-1");
  });

  // Once the core answered the command, the report or the kept settings are saved: a failing
  // read after it goes to the window's general error, never to the form as a refusal.
  describe("a read after a saved report or kept settings that fails", () => {
    const provenOf = (name: string): ProvenGuess => ({
      guess: { name, label: name, value: 60, unit: "mm", note: null, requirement: null },
      day: "2026-12-01",
      test_piece: null,
      delivery: "export_to_folder",
      version: 1,
    });
    const fine = { id: "o", outcome: "fine", defects: [], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 };
    const offered = job({
      outcome: fine,
      outcomes_count: 1,
      baseline_offer: { printer_id: "bambu-x2d", plate_type: "textured-pei", material_id: "pla-generic", replaces: null },
    } as Partial<PrintJob>);

    /** A core where, once the command answered, `failing` rejects: version 1, or the jobs. */
    function failingAfter(failing: "version_get" | "print_jobs", start: PrintJob) {
      const base = cableBoxClient();
      let answered = false;
      let jobs = [start];
      const now: Record<number, ProvenGuess[]> = { 1: [provenOf("width")] };
      const save = () => {
        answered = true;
        // The saved report proves the depth and no longer the width, for version 1 too.
        now[1] = [provenOf("depth")];
      };
      const print_outcome_record = vi.fn(() => {
        save();
        jobs = [offered];
        return Promise.resolve(offered);
      });
      const baseline_keep = vi.fn(() => {
        save();
        return Promise.resolve({ kept: {}, replaced: null });
      });
      const client = cableBoxClient({
        version_get: ((project: string, number: number) =>
          answered && failing === "version_get" && number === 1
            ? Promise.reject(new Error("version 1 could not be read"))
            : base.version_get(project, number).then((detail) => ({ ...detail, proven: now[number] ?? [] }))) as never,
        print_jobs: vi.fn(() => (answered && failing === "print_jobs" ? Promise.reject(new Error("the jobs could not be read")) : Promise.resolve(jobs))),
        print_outcome_record: print_outcome_record as never,
        baseline_keep: baseline_keep as never,
      });
      return { client, print_outcome_record, baseline_keep };
    }

    const older = (store: HotendStore) => store.getState().proven[1]?.map((entry) => entry.guess.name);

    it.each(["version_get", "print_jobs"] as const)("closes the form as saved when %s fails after print_outcome_record", async (failing) => {
      const core = failingAfter(failing, job());
      const store = await panel(core.client);
      expect(older(store)).toEqual(["width"]);
      fireEvent.click(screen.getByTestId("report-outcome-fine"));
      await act(async () => {
        fireEvent.click(screen.getByTestId("report-send"));
        await settled();
        await settled();
      });
      expect(core.print_outcome_record).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId("report-form")).toBeNull();
      expect(screen.getByTestId("report-summary")).toBeTruthy();
      expect(screen.queryByTestId("report-refused")).toBeNull();
      expect(store.getState().error).not.toBeNull();
      // Never the list from before the report: dropped when it could not be read, else the new one.
      expect(older(store)).not.toEqual(["width"]);
      expect(older(store)).toEqual(failing === "version_get" ? undefined : ["depth"]);
    });

    it.each(["version_get", "print_jobs"] as const)("shows the settings as kept when %s fails after baseline_keep", async (failing) => {
      const core = failingAfter(failing, offered);
      const store = await panel(core.client);
      expect(older(store)).toEqual(["width"]);
      await act(async () => {
        fireEvent.click(screen.getByTestId("baseline-keep"));
        await settled();
        await settled();
      });
      expect(core.baseline_keep).toHaveBeenCalledTimes(1);
      const offer = screen.getByTestId("baseline-offer");
      expect(offer.textContent).toContain(S.print.report.kept);
      expect(within(offer).queryByTestId("baseline-keep")).toBeNull();
      expect(screen.queryByTestId("report-refused")).toBeNull();
      expect(store.getState().error).not.toBeNull();
      expect(older(store)).not.toEqual(["width"]);
      expect(older(store)).toEqual(failing === "version_get" ? undefined : ["depth"]);
    });
  });

  it("asks nothing under a print the file check rejected", async () => {
    await panel(cableBoxClient({ print_jobs: vi.fn(() => Promise.resolve([job({ status: "rejected", reportable: false, report_rows: [] })])) }));
    expect(screen.queryByTestId("report-form")).toBeNull();
  });

  it("asks nothing under a print that is still pending", async () => {
    await panel(cableBoxClient({ print_jobs: vi.fn(() => Promise.resolve([job({ status: "pending", reportable: false, report_rows: [] })])) }));
    expect(screen.queryByTestId("report-form")).toBeNull();
  });
});

describe("the proven guesses of a version", () => {
  it("are read with the version and kept for Sizes", async () => {
    const proven: ProvenGuess[] = [
      {
        guess: { name: "width", label: "Inside width", value: 60, unit: "mm", note: null, requirement: null },
        day: "2026-12-01",
        test_piece: null,
        delivery: "export_to_folder",
        version: 1,
      },
    ];
    const base = cableBoxClient();
    const client = cableBoxClient({
      version_get: ((project: string, number: number) => base.version_get(project, number).then((detail) => ({ ...detail, proven }))) as never,
    });
    const store = createHotendStore(client);
    await store.getState().openProject(PROJECT);
    await settled();
    const current = store.getState().project?.project.current_version ?? 0;
    expect(store.getState().proven[current]).toEqual(proven);
  });
});

describe("what a report changes for the versions the window holds", () => {
  const provenOf = (name: string, day: string): ProvenGuess => ({
    guess: { name, label: name, value: 60, unit: "mm", note: null, requirement: null },
    day,
    test_piece: null,
    delivery: "export_to_folder",
    version: 1,
  });

  /** A client whose versions' proven lists and rows are what `now` says when asked. */
  function changing(now: Record<number, ProvenGuess[]>, extra: Partial<ReturnType<typeof cableBoxClient>> = {}) {
    const base = cableBoxClient();
    return cableBoxClient({
      version_get: ((project: string, number: number) =>
        base.version_get(project, number).then((detail) => ({ ...detail, proven: now[number] ?? [] }))) as never,
      ...extra,
    });
  }

  it("shows an older version's proven list as the core gives it after a saved report", async () => {
    const now: Record<number, ProvenGuess[]> = { 1: [provenOf("width", "2026-12-01")] };
    const store = createHotendStore(
      changing(now, {
        print_outcome_record: vi.fn(() => Promise.resolve(job())) as never,
        print_jobs: vi.fn(() => Promise.resolve([job()])),
      }),
    );
    await store.getState().openProject(PROJECT);
    await settled();
    expect(store.getState().proven[1]?.map((entry) => entry.guess.name)).toEqual(["width"]);
    // The report reopens the width and proves the depth, for version 1 too.
    now[1] = [provenOf("depth", "2026-12-02")];
    await store.getState().recordOutcome("job-1", { outcome: "fine", defects: [], rows: [], words: null });
    await settled();
    expect(store.getState().proven[1]?.map((entry) => entry.guess.name)).toEqual(["depth"]);
  });

  it("keeps the current version's views until the reads after a saved report replace them", async () => {
    const now: Record<number, ProvenGuess[]> = { 2: [provenOf("width", "2026-12-01")] };
    // While `holding`, every read waits until it is let go.
    let holding = false;
    const waiting: (() => void)[] = [];
    const base = changing(now);
    const store = createHotendStore(
      changing(now, {
        version_get: ((project: string, number: number) =>
          holding
            ? new Promise<void>((resolve) => {
                waiting.push(resolve);
              }).then(() => base.version_get(project, number))
            : base.version_get(project, number)) as never,
        print_outcome_record: vi.fn(() => Promise.resolve(job())) as never,
        print_jobs: vi.fn(() => Promise.resolve([job()])),
      }),
    );
    await store.getState().openProject(PROJECT);
    await settled();
    holding = true;
    now[2] = [provenOf("depth", "2026-12-02")];
    const saving = store.getState().recordOutcome("job-1", { outcome: "fine", defects: [], rows: [], words: null });
    await settled();
    // The reads are running: version 2 still shows what was read before.
    expect(waiting.length).toBeGreaterThan(0);
    expect(store.getState().proven[2]?.map((entry) => entry.guess.name)).toEqual(["width"]);
    holding = false;
    for (const resolve of waiting) resolve();
    await saving;
    expect(store.getState().proven[2]?.map((entry) => entry.guess.name)).toEqual(["depth"]);
  });

  it("reads every version's views again when the project is opened again, as after Settings", async () => {
    const now: Record<number, ProvenGuess[]> = { 1: [provenOf("width", "2026-12-01")] };
    const store = createHotendStore(changing(now));
    await store.getState().openProject(PROJECT);
    await settled();
    now[1] = [];
    await store.getState().openProject(PROJECT);
    await settled();
    expect(store.getState().proven[1]).toEqual([]);
  });

  it("keeps a version's proven list as the core gives it after a slice of it", async () => {
    const now: Record<number, ProvenGuess[]> = {};
    const store = createHotendStore(
      changing(now, {
        slice_run: vi.fn(() =>
          Promise.resolve({
            record: { project_id: PROJECT, version: 2, profile_hash: "h", profile: "demo-0.20mm", summary: null, job: { plate: 1 }, created_at_ms: 1 },
            summary: { status: "ok", output: "a.gcode.3mf", sha256: "s", time_s: 60, filament: [], layers: 4, warnings: [], slicer: { name: "x", version: "1" } },
            preparation: null,
            output_path: "/data/a.gcode.3mf",
          } as unknown as SliceOutcome),
        ),
      }),
    );
    await store.getState().openProject(PROJECT);
    await settled();
    expect(store.getState().proven[2]).toEqual([]);
    // The core now claims a guess for version 2; the slice reads its rows and proofs again.
    now[2] = [provenOf("width", "2026-12-03")];
    await store.getState().sliceNow();
    await settled();
    expect(store.getState().proven[2]?.map((entry) => entry.guess.name)).toEqual(["width"]);
  });
});

describe("a characteristic of the use contract", () => {
  const USE = { ref: "use:comes_out", kind: "use", label: "Could you take the device out by hand without forcing it?", value: null, unit: "" };

  it("is answered Yes, No or Not tried, sent by its reference, and shown in the summary", async () => {
    const acts = show(job({ report_rows: [...ROWS, USE] }));
    fireEvent.click(screen.getByTestId("report-outcome-fine"));
    const row = within(screen.getByTestId("report-row-use:comes_out"));
    expect(row.getByText(USE.label)).toBeTruthy();
    expect(row.queryByText(S.print.report.answers.too_tight ?? "")).toBeNull();
    expect(row.getByText(S.print.report.answers.yes ?? "")).toBeTruthy();
    expect(row.getByText(S.print.report.answers.not_tried ?? "")).toBeTruthy();
    expect(screen.queryByTestId("report-measured-use:comes_out")).toBeNull();
    fireEvent.click(row.getByText(S.print.report.answers.no ?? ""));
    await act(async () => {
      fireEvent.click(screen.getByTestId("report-send"));
      await settled();
    });
    expect(acts.record).toHaveBeenCalledWith("job-1", {
      outcome: "fine",
      defects: [],
      rows: [{ ref: "use:comes_out", answer: "no" }],
      words: null,
    });
    cleanup();
    show(
      job({
        report_rows: [...ROWS, USE],
        outcome: {
          id: "o",
          outcome: "fine",
          defects: [],
          rows: [{ ref: "use:comes_out", answer: "no", printed: { what: "The phone comes out by hand", what_sha256: "ab", state: "checked" } }],
          words: null,
          simulated: false,
          test_piece: null,
          created_at_ms: 1,
        },
        outcomes_count: 1,
      } as unknown as Partial<PrintJob>),
    );
    expect(screen.getByTestId("report-summary").textContent).toContain(`${USE.label}: No`);
  });
});
