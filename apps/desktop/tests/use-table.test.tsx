// The use table of the Print review: the core's rows, caveats and assumptions as they are,
// most open first, with no green tick on any row, and the line that says what it does not say.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { UseTable } from "@/lib/core";
import { UseTableView, rowKindOf } from "@/hotend/inspector/PrintPanel";
import { S } from "@/hotend/strings";

afterEach(cleanup);

const table: UseTable = {
  rows: [
    { id: "walls", state: "not_declared", open: true, line: '"Walls": not declared in the model; the case card asks for it' },
    { id: "grips", state: "on_guess", open: true, line: '"Grips" (feature "lip"): checked on the model, rests on a guess' },
    { id: "comes_out", state: "checked", open: false, line: '"Comes out": checked on the model' },
    { id: "thick", state: "proven_by_print", open: false, line: '"Thick": your print of 2026-12-01 agrees' },
  ],
  rows_more: 2,
  caveats: ['"Overhangs": not answered in the model', '"Cracks": handled by "Comes out"'],
  assumptions: ['"Softens": assumed, because "indoors"'],
  characteristics: 6,
  open: 4,
  assumed: 1,
};

describe("the use table of the Print review", () => {
  it("shows the core's lines in its order, then the caveats and the assumptions", () => {
    render(<UseTableView table={table} />);
    const rows = within(screen.getByTestId("review-use-rows")).getAllByRole("listitem");
    expect(rows.map((row) => row.textContent)).toEqual([...table.rows.map((row) => row.line), S.purpose.useTableMore(2)]);
    expect(within(screen.getByTestId("review-caveats")).getAllByRole("listitem").map((row) => row.textContent)).toEqual(table.caveats);
    expect(within(screen.getByTestId("review-assumptions")).getAllByRole("listitem").map((row) => row.textContent)).toEqual(
      table.assumptions,
    );
    expect(screen.getByText(S.purpose.assumptionsHeading)).toBeTruthy();
    expect(screen.getByText(S.purpose.useTableLimits)).toBeTruthy();
  });

  it("never gives a row the green tick", () => {
    expect(table.rows.map(rowKindOf)).toEqual(["question", "note", "fact", "history"]);
    for (const state of ["checked", "measured", "not_met", "to_test", "to_measure", "cannot_check", "not_checked", "x"])
      expect(rowKindOf({ id: "a", state, open: true, line: "" })).not.toBe("ok");
  });

  it("leaves out an empty list of caveats or assumptions", () => {
    render(<UseTableView table={{ ...table, caveats: [], assumptions: [], rows_more: 0 }} />);
    expect(screen.queryByTestId("review-caveats")).toBeNull();
    expect(screen.queryByTestId("review-assumptions")).toBeNull();
    expect(screen.queryByText(S.purpose.useTableMore(0))).toBeNull();
  });
});
