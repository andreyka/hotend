import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { waysOf } from "@/hotend/inspector/PreparePanel";
import { ToolpathDetails } from "@/hotend/inspector/ToolpathDetails";
import type { ToolpathAssessment } from "@/lib/core";

afterEach(cleanup);

const assessment: ToolpathAssessment = {
  first_layer_contact_mm2: 43.2,
  first_layer_islands: 2,
  smallest_island_mm2: 7,
  islands_without_brim: null,
  unsupported_islands: 1,
  first_unsupported_layer: 28,
  model_size_mm: [40, 20, 8.2],
  planned_size_mm: [40, 20, 8],
  pieces_expected: 2,
  pieces_compared: 1,
  max_size_delta_mm: [0, 0, 0.2],
  max_position_delta_mm: 0.01,
};

it("shows contact, a suspicious layer and incomplete coverage separately", () => {
  render(<ToolpathDetails paths={assessment} />);
  expect(screen.getByText(/43 mm² across 2 patches/)).toBeTruthy();
  expect(screen.getByText(/first on layer 28/)).toBeTruthy();
  expect(screen.getByText(/1 of 2 pieces compared/)).toBeTruthy();
  expect(screen.getByText("40 × 20 × 8.2 mm")).toBeTruthy();
  expect(screen.queryByText(/without nearby brim/)).toBeNull();
});

it("does not turn unknown layer coverage into zero risk", () => {
  render(<ToolpathDetails paths={{ ...assessment, unsupported_islands: null, first_unsupported_layer: null }} />);
  expect(screen.getByText("Could not measure")).toBeTruthy();
});

it("takes the recommendation from the planner and rejects an unreachable suggestion", () => {
  const ways = waysOf({ candidates: [
    { up: [1,0,0], fits_reach: false, recommended: true },
    { up: [0,1,0], fits_reach: true, above_preferred_height: true },
    { up: [0,0,1], fits_reach: true, recommended: true },
  ] });
  expect(ways.map(w => w.recommended)).toEqual([false, false, true]);
  expect(ways.map(w => w.limit)).toEqual(["Outside printer reach","Above verified print height",null]);
});

it("shows the full sliced pose comparison only when one was made", () => {
  const { rerender } = render(<ToolpathDetails paths={assessment} />);
  expect(screen.queryByTestId("orientation-comparison")).toBeNull();
  const message = "Used the original orientation for more first-layer contact.";
  rerender(<ToolpathDetails paths={assessment} comparison={message} />);
  expect(screen.getByText("Why this orientation")).toBeTruthy();
  expect(screen.getByText(message)).toBeTruthy();
});

it("distinguishes a missing support estimate from a measured zero and scales longer lengths", () => {
  const { rerender } = render(<ToolpathDetails paths={assessment} />);
  expect(screen.queryByText(/filament for supports/i)).toBeNull();
  rerender(<ToolpathDetails paths={{ ...assessment, support_filament_mm: 0 }} />);
  expect(screen.getByText(/filament for supports/i)).toBeTruthy();
  expect(screen.getByText("0 mm")).toBeTruthy();
  rerender(<ToolpathDetails paths={{ ...assessment, support_filament_mm: 1175.2 }} />);
  expect(screen.getByText("1.175 m")).toBeTruthy();
});

it("estimates mass and share only with a single measured filament", () => {
  const spool = { slot: 1, grams: 15, metres: 5, nozzle_id: 1 };
  const paths = { ...assessment, support_filament_mm: 500 };
  const { rerender } = render(<ToolpathDetails paths={paths} filament={[spool]} />);
  expect(screen.getByText("1.5 g · 10% · 500 mm")).toBeTruthy();
  rerender(<ToolpathDetails paths={paths} filament={[spool, { ...spool, slot: 2 }]} />);
  expect(screen.getByText("500 mm")).toBeTruthy();
  rerender(<ToolpathDetails paths={paths} filament={[{ ...spool, metres: 0 }]} />);
  expect(screen.getByText("500 mm")).toBeTruthy();
});
