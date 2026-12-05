// The question about a print the printer reported ended reaches the home page: the project
// card says so on its existing status line and opens the Print stage of that project.
import { act, cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import type { CoreClient, PrintJob } from "@/lib/core";
import { HotendProvider } from "@/hotend/context";
import { Home } from "@/hotend/Home";
import { S } from "@/hotend/strings";

import { cableBoxClient, PROJECT, settled } from "./cable-box";

afterEach(cleanup);

async function home(answers: Partial<CoreClient>) {
  render(
    <MemoryRouter>
      <CoreContext value={cableBoxClient(answers)}>
        <HostProvider>
          <HotendProvider>
            <Home />
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await settled();
  });
}

const job = (change: Partial<PrintJob> = {}): PrintJob =>
  ({
    id: "job-1",
    project_id: PROJECT,
    version: 2,
    slice_sha256: "s",
    note: "",
    status: "handed_off",
    delivery: "bambu_connect",
    created_at_ms: 1,
    updated_at_ms: 2,
    asks_report: false,
    detail: { simulated: false, path: null, message: null, problems: [], findings: [], link: null, phase: null, headline: null, progress_percent: null, remaining_minutes: null, layers: null, printer_end: null },
    ...change,
  }) as unknown as PrintJob;

const ended = job({
  asks_report: true,
  detail: { ...job().detail, printer_end: { ended: "finished", at_ms: 1, matched: "file", words: null, suggested: null } } as PrintJob["detail"],
});

describe("the home page and a print the printer reported ended", () => {
  it("marks the project card and opens the Print stage of that project", async () => {
    await home({ print_jobs: vi.fn(() => Promise.resolve([ended])) });
    const status = screen.getByTestId("card-status");
    expect(status.getAttribute("data-state")).toBe("asks-report");
    expect(status.textContent).toBe(S.card.reportAsked);
    const link = screen.getByTestId("project-card").querySelector("a");
    expect(link?.getAttribute("href")).toBe(`/hotend/p/${PROJECT}/print`);
  });

  it("keeps the card as it was when nothing asks for a report", async () => {
    await home({ print_jobs: vi.fn(() => Promise.resolve([job()])) });
    const status = screen.getByTestId("card-status");
    expect(status.getAttribute("data-state")).toBeNull();
    expect(status.textContent).not.toContain(S.card.reportAsked);
    expect(screen.getByTestId("project-card").querySelector("a")?.getAttribute("href")).toBe(`/hotend/p/${PROJECT}/design`);
  });
});
