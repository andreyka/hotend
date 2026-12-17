// The design review of the Print review: a review only on the click and only while reviews are
// on, the core's lines as they are, and the doubts sent to the assistant only on a second
// click, shown first as they go.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DesignReview } from "@/lib/core";
import { DesignReviewView, type DesignReviewActions } from "@/hotend/inspector/PrintPanel";
import { S } from "@/hotend/strings";

afterEach(cleanup);

const design: DesignReview = {
  outcome: "ok",
  verdict: "fix",
  model: "claude-fable-5-2",
  at_ms: 1,
  findings: [{ row: "grips", kind: "unproven", doubt: "The lip ends short", why: "", again: null, where: "section XZ" }],
  lines: [
    "Reviewer's doubts (claude-fable-5-2):",
    '- grips "The lip keeps the phone in": "The lip ends short" (unproven, in section XZ)',
    "Another model's doubts, not checks: they mark nothing as checked and stop no print.",
  ],
  message: "Hotend's design reviewer raised these doubts about version 2.\n- grips ...\n",
};

function actions(overrides: Partial<DesignReviewActions> = {}): DesignReviewActions {
  return {
    run: vi.fn(() => Promise.resolve(design)),
    stop: vi.fn(),
    send: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
}

describe("the design review of the Print review", () => {
  it("asks nothing before a review, then shows the core's lines", async () => {
    const act = actions();
    render(<DesignReviewView design={null} offer={{ consented: true, model: "claude-fable-5-2" }} actions={act} />);
    expect(act.run).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("design-review-run"));
    await waitFor(() => expect(screen.getByTestId("design-review-lines")).toBeTruthy());
    expect(act.run).toHaveBeenCalledTimes(1);
    const lines = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(lines).toEqual(design.lines);
    fireEvent.click(screen.getByTestId("design-review-run"));
    await waitFor(() => expect(act.run).toHaveBeenCalledTimes(2));
  });

  it("discloses text and images without promising a price for a local model", () => {
    render(<DesignReviewView design={null} offer={{ consented: true, model: "vision:local" }} actions={actions()} />);
    const note = screen.getByText(/vision:local/).textContent;
    expect(note).toContain("design text and model images");
    expect(note).toContain("With your permission");
    expect(note).toContain("up to two pictures from this chat");
    expect(note).not.toContain("on your key");
  });

  it("offers no button while reviews are off and says where to turn them on", () => {
    render(<DesignReviewView design={null} offer={{ consented: false, model: "m" }} actions={actions()} />);
    expect(screen.queryByTestId("design-review-run")).toBeNull();
    expect(screen.getByText(S.designReview.off)).toBeTruthy();
  });

  it("sends the doubts only on the second click, as they were shown", async () => {
    const act = actions();
    render(<DesignReviewView design={design} offer={{ consented: true, model: "m" }} actions={act} />);
    fireEvent.click(screen.getByTestId("design-review-ask"));
    expect(screen.getByTestId("design-review-message").textContent).toBe(design.message);
    expect(act.send).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("design-review-send"));
    await waitFor(() => expect(screen.getByTestId("design-review-sent")).toBeTruthy());
    expect(act.send).toHaveBeenCalledWith(design.message);
    expect(act.run).not.toHaveBeenCalled();
  });

  it("says why a review failed and offers nothing without a provider for it", async () => {
    const act = actions({ run: vi.fn(() => Promise.reject({ kind: "not_configured", message: "design reviews are off" })) });
    render(<DesignReviewView design={null} offer={{ consented: true, model: "m" }} actions={act} />);
    fireEvent.click(screen.getByTestId("design-review-run"));
    await waitFor(() => expect(screen.getByTestId("design-review-failure").textContent).toBe("design reviews are off"));
    cleanup();
    const { container } = render(<DesignReviewView design={null} offer={null} actions={actions()} />);
    expect(container.textContent).toBe("");
  });

  it("stops a review still running when the panel goes away, and only then", async () => {
    let finish: (review: DesignReview) => void = () => undefined;
    const act = actions({ run: vi.fn(() => new Promise<DesignReview>((resolve) => (finish = resolve))) });
    const { unmount } = render(<DesignReviewView design={null} offer={{ consented: true, model: "m" }} actions={act} />);
    fireEvent.click(screen.getByTestId("design-review-run"));
    await waitFor(() => expect(screen.getByTestId("design-review-running")).toBeTruthy());
    unmount();
    expect(act.stop).toHaveBeenCalledTimes(1);
    finish(design);
    cleanup();
    const done = actions();
    const second = render(<DesignReviewView design={null} offer={{ consented: true, model: "m" }} actions={done} />);
    fireEvent.click(screen.getByTestId("design-review-run"));
    await waitFor(() => expect(screen.getByTestId("design-review-lines")).toBeTruthy());
    second.unmount();
    expect(done.stop).not.toHaveBeenCalled();
  });

  it("shows a stored review without a button when no review can be asked for", () => {
    render(<DesignReviewView design={{ ...design, outcome: "cut", findings: [], lines: ["Reviewer's doubts (m):", "The review was cut off before it ended; it shows no doubts."], message: null }} offer={null} actions={actions()} />);
    expect(screen.queryByTestId("design-review-run")).toBeNull();
    expect(screen.queryByTestId("design-review-ask")).toBeNull();
    expect(screen.getByTestId("design-review-lines").getAttribute("data-outcome")).toBe("cut");
    expect(screen.getByText(S.designReview.heading)).toBeTruthy();
  });
});
