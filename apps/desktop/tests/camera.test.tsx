// The printer's camera: off by default; switching it on shows at once that the AI check is
// on and where the pictures go; Cisco's sentence where the decoder is controlled, with the
// licence page; no fetch button yet; a picture now only with the decoder and a linked
// printer; the one offer to set it up; a print's pictures that play and are removed at once.
// Every picture here is invented.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { CameraDecoder, CameraSettings, PrintCameraPictures } from "@/lib/core";
import { CameraCardView, CameraOfferView, CameraStripView, cameraOf, offerDue, type CameraCardActions } from "@/hotend/camera";
import { H } from "@/host/strings";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const NOTICE = "OpenH264 Video Codec provided by Cisco Systems, Inc.";
const OFF: CameraSettings = cameraOf(null);
const decoder = (status: CameraDecoder["status"], helper_found = true): CameraDecoder => ({
  status,
  file: "libopenh264-2.7.0-linux64.8.so",
  notice: NOTICE,
  helper_found,
});

function actions(overrides: Partial<CameraCardActions> = {}): CameraCardActions {
  return {
    change: vi.fn(() => Promise.resolve(true)),
    remove: vi.fn(() => Promise.resolve(decoder("not_fetched"))),
    take: vi.fn(() => Promise.resolve({ width: 1568, height: 882, preview_png_base64: "cGljdHVyZQ==", taken_at_ms: 1 })),
    licence: vi.fn(),
    ...overrides,
  };
}

const PROVIDER = { kind: "anthropic" as const, model: "claude-opus-5-5" };

describe("the camera card", () => {
  it("is off by default with the AI check on, and shows where pictures go once switched on", () => {
    expect(OFF).toEqual({ enabled: false, ai_check: true, ai_checks_per_print: 5, offer_dismissed: false });
    const act = actions();
    const { rerender } = render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-state").textContent).toBe(H.camera.off);
    expect(screen.queryByTestId("camera-ai")).toBeNull();
    expect(screen.queryByTestId("camera-notes")).toBeNull();
    expect(screen.queryByTestId("camera-take")).toBeNull();
    fireEvent.click(screen.getByTestId("camera-switch"));
    expect(act.change).toHaveBeenCalledWith({ ...OFF, enabled: true });
    rerender(<CameraCardView camera={{ ...OFF, enabled: true }} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-ai-state").textContent).toBe(H.camera.aiOn("Anthropic", "claude-opus-5-5", 5));
    // Switched on: the printer must offer its live view, and the pictures may show the room.
    expect(screen.getByTestId("camera-notes").textContent).toBe(H.camera.liveView + H.camera.room);
    rerender(<CameraCardView camera={{ ...OFF, enabled: true }} decoder={decoder("not_fetched")} provider={null} linked actions={act} />);
    expect(screen.getByTestId("camera-ai-state").textContent).toBe(H.camera.aiNoModel);
    rerender(
      <CameraCardView camera={{ ...OFF, enabled: true, ai_check: false }} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />,
    );
    expect(screen.getByTestId("camera-ai-state").textContent).toBe(H.camera.aiOff);
  });

  it("shows Cisco's sentence and the licence page, and no fetch button before the fetch exists", () => {
    const act = actions();
    render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-notice").textContent).toBe(NOTICE);
    expect(screen.getByTestId("camera-decoder-state").textContent).toBe(H.camera.notFetched);
    expect(screen.queryByText(/^Fetch/)).toBeNull();
    expect(screen.queryByTestId("camera-decoder-remove")).toBeNull();
    fireEvent.click(screen.getByTestId("camera-licence-page"));
    expect(act.licence).toHaveBeenCalledTimes(1);
  });

  it("removes a fetched decoder and shows where it stands then", async () => {
    const act = actions();
    render(<CameraCardView camera={OFF} decoder={decoder("ready")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-decoder-state").textContent).toBe(H.camera.ready);
    fireEvent.click(screen.getByTestId("camera-decoder-remove"));
    await waitFor(() => expect(screen.getByTestId("camera-decoder-state").dataset.status).toBe("not_fetched"));
    expect(act.remove).toHaveBeenCalledTimes(1);
  });

  it("takes a picture now only with the decoder ready and the printer linked, and shows it", async () => {
    const on = { ...OFF, enabled: true };
    const act = actions();
    const { rerender } = render(<CameraCardView camera={on} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    expect((screen.getByTestId("camera-take") as HTMLButtonElement).disabled).toBe(true);
    rerender(<CameraCardView camera={on} decoder={decoder("ready")} provider={PROVIDER} linked={false} actions={act} />);
    expect((screen.getByTestId("camera-take") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(H.camera.needsPrinter)).toBeTruthy();
    rerender(<CameraCardView camera={on} decoder={decoder("ready", false)} provider={PROVIDER} linked actions={act} />);
    expect((screen.getByTestId("camera-take") as HTMLButtonElement).disabled).toBe(true);
    rerender(<CameraCardView camera={on} decoder={decoder("ready")} provider={PROVIDER} linked actions={act} />);
    fireEvent.click(screen.getByTestId("camera-take"));
    await waitFor(() => expect(screen.getByTestId("camera-picture")).toBeTruthy());
    expect(act.take).toHaveBeenCalledTimes(1);
  });

  it("says why a picture was refused, in the core's words", async () => {
    const act = actions({ take: vi.fn(() => Promise.reject({ kind: "invalid_input", message: "The camera gave no picture: it timed out.", next_step: "Try again." })) });
    render(<CameraCardView camera={{ ...OFF, enabled: true }} decoder={decoder("ready")} provider={PROVIDER} linked actions={act} />);
    fireEvent.click(screen.getByTestId("camera-take"));
    await waitFor(() => expect(screen.getByText("The camera gave no picture: it timed out.")).toBeTruthy());
    expect(screen.queryByTestId("camera-picture")).toBeNull();
  });
});

describe("the offer to set the camera up", () => {
  it("is due only with a linked printer, the camera off and the offer not dismissed", () => {
    expect(offerDue(OFF, true)).toBe(true);
    expect(offerDue(OFF, false)).toBe(false);
    expect(offerDue({ ...OFF, enabled: true }, true)).toBe(false);
    expect(offerDue({ ...OFF, offer_dismissed: true }, true)).toBe(false);
  });

  it("sets up or dismisses", () => {
    const setUp = vi.fn();
    const dismiss = vi.fn();
    render(<CameraOfferView onSetUp={setUp} onDismiss={dismiss} />);
    fireEvent.click(screen.getByTestId("camera-offer-set-up"));
    fireEvent.click(screen.getByTestId("camera-offer-dismiss"));
    expect(setUp).toHaveBeenCalledTimes(1);
    expect(dismiss).toHaveBeenCalledTimes(1);
  });
});

describe("a print's camera pictures", () => {
  const pictures = (count: number, rested = false): PrintCameraPictures => ({
    job_id: "job-1",
    rested,
    stills: Array.from({ length: count }, (_, n) => ({
      sha256: String(n).repeat(64).slice(0, 64),
      width: 1568,
      height: 882,
      moment: n === 0 ? "first_layer" : "interval",
      layer: n + 2,
      total_layers: 50,
      taken_at_ms: n * 60_000,
      preview_png_base64: `cHJldmlldw${n}`,
    })),
  });

  it("shows the newest, plays them one after another and removes them all", async () => {
    vi.useFakeTimers();
    const remove = vi.fn(() => Promise.resolve());
    render(<CameraStripView pictures={pictures(3)} onDelete={remove} />);
    const shown = () => (screen.getByTestId("camera-strip-picture") as HTMLImageElement).src;
    expect(shown()).toContain("cHJldmlldw2");
    fireEvent.click(screen.getByTestId("camera-strip-play"));
    act(() => vi.advanceTimersByTime(400));
    expect(shown()).toContain("cHJldmlldw0");
    act(() => vi.advanceTimersByTime(400));
    expect(shown()).toContain("cHJldmlldw1");
    expect(screen.getByTestId("camera-strip-caption").textContent).toContain("layer 3 of 50");
    fireEvent.click(screen.getByTestId("camera-strip-delete"));
    expect(remove).toHaveBeenCalledTimes(1);
    expect(screen.getByText(H.camera.deleteAll)).toBeTruthy();
  });

  it("says when there are none and when the camera rested", () => {
    render(<CameraStripView pictures={pictures(0, true)} onDelete={() => Promise.resolve()} />);
    expect(screen.getByTestId("camera-strip-none").textContent).toBe(H.camera.none);
    expect(screen.getByTestId("camera-rested").textContent).toBe(H.camera.rested);
  });
});
