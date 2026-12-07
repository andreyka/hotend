// The person's own pictures of a print (PROTOCOL 8.2, "Pictures of a print"): shown under
// their report with the previews the core drew again, added from the system's picker (the
// page names the report only, never a file), at most three, each removable; read-only and
// silent when empty where a review answers the report. Every picture here is invented.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PersonPicture, PrintJob } from "@/lib/core";
import { type PictureActions, PrintReport, ReportPictures } from "@/hotend/inspector/PrintReport";
import { S } from "@/hotend/strings";

afterEach(cleanup);

const picture = (n: number, name = `photo ${n}.jpg`): PersonPicture => ({
  sha256: String(n).repeat(64).slice(0, 64),
  width: 1568,
  height: 1045,
  name,
  added_at_ms: n,
  preview_png_base64: `cHJldmlldw${n}`,
});

function actions(start: PersonPicture[]) {
  let kept = [...start];
  // Each names the report it is for; the list here is one report's.
  const list = vi.fn((report: string) => {
    void report;
    return Promise.resolve(kept);
  });
  const add = vi.fn((report: string): Promise<PersonPicture[] | null> => {
    void report;
    kept = [...kept, picture(kept.length + 1)];
    return Promise.resolve(kept);
  });
  const remove = vi.fn((_report: string, sha256: string) => {
    kept = kept.filter((one) => one.sha256 !== sha256);
    return Promise.resolve(kept);
  });
  return { list, add, remove } satisfies PictureActions;
}

async function settle() {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("a report's pictures", () => {
  it("shows the previews with their cleaned names and adds one from the picker", async () => {
    const acts = actions([picture(1, "corner\nof the case.jpg")]);
    render(<ReportPictures reportId="rep-1" {...acts} editable />);
    await settle();
    expect(acts.list).toHaveBeenCalledWith("rep-1");
    const image = screen.getByAltText(S.print.pictures.alt(1));
    expect(image.getAttribute("src")).toBe("data:image/png;base64,cHJldmlldw1");
    expect(screen.getByText("corner of the case.jpg")).toBeTruthy();
    expect(screen.getByText(S.print.pictures.stays)).toBeTruthy();

    fireEvent.click(screen.getByTestId("picture-add"));
    await settle();
    // The page names the report alone: the file comes from the system's picker.
    expect(acts.add).toHaveBeenCalledWith("rep-1");
    expect(acts.add.mock.calls[0]).toHaveLength(1);
    expect(screen.getByTestId("picture-2")).toBeTruthy();
  });

  it("keeps the list when the picker is cancelled and shows a refusal in the core's words", async () => {
    const acts = actions([]);
    acts.add.mockImplementationOnce(() => Promise.resolve(null));
    render(<ReportPictures reportId="rep-1" {...acts} editable />);
    await settle();
    fireEvent.click(screen.getByTestId("picture-add"));
    await settle();
    expect(screen.queryByTestId("picture-1")).toBeNull();
    expect(screen.queryByTestId("pictures-refused")).toBeNull();

    acts.add.mockImplementationOnce(() => Promise.reject(new Error("That picture is animated: choose a still photo.")));
    fireEvent.click(screen.getByTestId("picture-add"));
    await settle();
    expect(screen.getByTestId("pictures-refused").textContent).toBe("That picture is animated: choose a still photo.");
  });

  it("offers no fourth and removes each by its hash", async () => {
    const acts = actions([picture(1), picture(2), picture(3)]);
    render(<ReportPictures reportId="rep-1" {...acts} editable />);
    await settle();
    expect(screen.queryByTestId("picture-add")).toBeNull();
    expect(screen.getByTestId("pictures-full").textContent).toBe(S.print.pictures.full);

    fireEvent.click(screen.getByRole("button", { name: S.print.pictures.removeOne(2) }));
    await settle();
    expect(acts.remove).toHaveBeenCalledWith("rep-1", picture(2).sha256);
    expect(screen.queryByTestId("picture-3")).toBeNull();
    expect(screen.getByTestId("picture-add")).toBeTruthy();
  });

  it("is read-only where a review answers the report, and silent without pictures", async () => {
    const none = actions([]);
    const { container } = render(<ReportPictures reportId="rep-1" {...none} editable={false} />);
    await settle();
    expect(container.textContent).toBe("");
    cleanup();

    const some = actions([picture(1)]);
    render(<ReportPictures reportId="rep-1" {...some} editable={false} />);
    await settle();
    expect(screen.getByAltText(S.print.pictures.alt(1))).toBeTruthy();
    expect(screen.queryByTestId("picture-add")).toBeNull();
    expect(screen.queryByTestId("picture-remove-1")).toBeNull();
  });

  it("shows under the summary of the newest report in the Print panel", async () => {
    const job = {
      id: "job-1",
      project_id: "p",
      version: 2,
      slice_sha256: "ff",
      note: "",
      status: "exported",
      delivery: "export_to_folder",
      created_at_ms: 1,
      updated_at_ms: 1,
      detail: { simulated: false, path: null, windows_path: null, message: null, problems: [], findings: [], link: null, opened: null, opener: null, phase: null, headline: null, progress_percent: null, remaining_minutes: null },
      reportable: true,
      report_rows: [],
      outcome: { id: "rep-9", outcome: "defects", defects: ["stringing"], rows: [], words: "", simulated: false, test_piece: null, created_at_ms: 1 },
    } as unknown as PrintJob;
    const pictures = actions([picture(1)]);
    const none = () => Promise.resolve();
    render(
      <MemoryRouter>
        <PrintReport job={job} jobs={[job]} result={undefined} actions={{ record: none, keep: none, sliceTestPiece: none, askFix: none, pictures }} />
      </MemoryRouter>,
    );
    await settle();
    expect(pictures.list).toHaveBeenCalledWith("rep-9");
    expect(screen.getByTestId("report-pictures")).toBeTruthy();
    expect(screen.getByTestId("picture-1")).toBeTruthy();
  });
});
