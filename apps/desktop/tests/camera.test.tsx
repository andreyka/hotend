// The printer's camera: off by default; switching it on shows at once that the AI check is
// on and where the pictures go; Cisco's sentence where the decoder is controlled, with the
// licence page; the fetch from Cisco on a click, and the licence the record carries; a
// picture now only with the decoder and a linked
// printer; the one offer to set it up; a print's pictures that play and are removed at once.
// Every picture here is invented.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { CameraDecoder, CameraSettings, PrintCameraPictures } from "@/lib/core";
import {
  CameraCardView,
  CameraOfferView,
  CameraStripView,
  CameraWatch,
  WATCH_AWAY_MS,
  WATCH_LEAST_MS,
  cameraOf,
  offerDue,
  type CameraCardActions,
} from "@/hotend/camera";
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
  look_cost: "One look costs at most about 2 cents, at Anthropic's list prices.",
  licence: null,
});

function actions(overrides: Partial<CameraCardActions> = {}): CameraCardActions {
  return {
    change: vi.fn(() => Promise.resolve(true)),
    fetch: vi.fn(() => Promise.resolve({ ...decoder("ready"), licence: "An invented licence text." })),
    remove: vi.fn(() => Promise.resolve(decoder("not_fetched"))),
    take: vi.fn(() => Promise.resolve({ width: 1568, height: 882, preview_png_base64: "cGljdHVyZQ==", taken_at_ms: 1, key_pictures_only: false })),
    licence: vi.fn(() => Promise.resolve(null)),
    ...overrides,
  };
}

const PROVIDER = { kind: "anthropic" as const, model: "claude-opus-5-5" };

describe("the camera card", () => {
  it("keeps capture local until a separate opt-in that names the destination, scope and cost", async () => {
    expect(OFF).toEqual({ enabled: false, ai_check: false, ai_checks_per_print: 5, offer_dismissed: false });
    const act = actions();
    const view = (camera: CameraSettings) => (
      <CameraCardView camera={camera} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />
    );
    // Older settings could leave the AI flag on when the camera was off.
    const { rerender } = render(view({ ...OFF, ai_check: true }));
    expect(screen.getByTestId("camera-state").textContent).toBe(H.camera.off);
    expect(screen.queryByTestId("camera-ai")).toBeNull();
    expect(screen.queryByTestId("camera-notes")).toBeNull();
    expect(screen.queryByTestId("camera-take")).toBeNull();
    fireEvent.click(screen.getByTestId("camera-switch"));
    const local = { ...OFF, enabled: true };
    await waitFor(() => expect(act.change).toHaveBeenCalledWith(local));
    rerender(view(local));
    expect(screen.getByTestId("camera-notes").textContent).toBe(H.camera.liveView + H.camera.room);
    expect(screen.getByTestId("camera-ai-state").textContent).toBe(H.camera.aiOff);
    expect(screen.getByTestId("camera-ai-sharing").textContent).toBe(H.camera.aiSharing("Anthropic", "claude-opus-5-5", 5));
    expect(screen.getByTestId("camera-ai-sharing").textContent).toContain("up to nine earlier pictures");
    expect(screen.getByTestId("camera-ai-cost").textContent).toBe(decoder("not_fetched").look_cost);
    expect(screen.getByTestId("camera-ai-switch").getAttribute("aria-describedby")).toBe("camera-ai-sharing");

    fireEvent.click(screen.getByTestId("camera-ai-switch"));
    const sharing = { ...local, ai_check: true };
    await waitFor(() => expect(act.change).toHaveBeenLastCalledWith(sharing));
    rerender(view(sharing));
    expect(screen.getByTestId("camera-ai-state").textContent).toBe(H.camera.aiOn);
    fireEvent.click(screen.getByTestId("camera-ai-switch"));
    await waitFor(() => expect(act.change).toHaveBeenLastCalledWith(local));
    fireEvent.click(screen.getByTestId("camera-switch"));
    await waitFor(() => expect(act.change).toHaveBeenLastCalledWith(OFF));
  });

  it("does not offer to enable sharing without a provider that can take pictures", async () => {
    const act = actions();
    const local = { ...OFF, enabled: true };
    const { rerender } = render(
      <CameraCardView camera={local} decoder={{ ...decoder("ready"), look_cost: null }} provider={PROVIDER} linked actions={act} />,
    );
    expect(screen.getByTestId("camera-ai-sharing").textContent).toBe(H.camera.aiNoPictures);
    expect(screen.queryByTestId("camera-ai-cost")).toBeNull();
    fireEvent.click(screen.getByTestId("camera-ai-switch"));
    rerender(<CameraCardView camera={local} decoder={decoder("ready")} provider={null} linked actions={act} />);
    expect(screen.getByTestId("camera-ai-sharing").textContent).toBe(H.camera.aiNoModel);
    fireEvent.click(screen.getByTestId("camera-ai-switch"));
    expect(act.change).not.toHaveBeenCalled();
    // Revocation stays available even if the current provider or cost is unavailable.
    rerender(<CameraCardView camera={{ ...local, ai_check: true }} decoder={null} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-ai-sharing").textContent).toBe(H.camera.aiUnknown);
    fireEvent.click(screen.getByTestId("camera-ai-switch"));
    await waitFor(() => expect(act.change).toHaveBeenCalledWith(local));
  });

  it("shows Cisco's sentence, the licence page and what Fetch downloads, and fetches only on a click", async () => {
    const act = actions();
    render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-notice").textContent).toBe(NOTICE);
    expect(screen.getByTestId("camera-decoder-state").textContent).toBe(H.camera.notFetched);
    expect(screen.getByTestId("camera-decoder-fetch-area").textContent).toContain(H.camera.fetchWhat);
    expect(screen.queryByTestId("camera-decoder-remove")).toBeNull();
    expect(screen.queryByTestId("camera-licence-fetched")).toBeNull();
    expect(act.fetch).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("camera-licence-page"));
    expect(act.licence).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("camera-decoder-fetch"));
    await waitFor(() => expect(screen.getByTestId("camera-decoder-state").dataset.status).toBe("ready"));
    expect(act.fetch).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("camera-decoder-fetch")).toBeNull();
    // The licence the fetched record carries is shown under Licence.
    expect(screen.getByTestId("camera-licence-text").textContent).toBe("An invented licence text.");
  });

  it("fetches once however often the button is clicked while it runs, and says it is fetching", async () => {
    let finish: (decoder: CameraDecoder) => void = () => undefined;
    const act = actions({ fetch: vi.fn(() => new Promise<CameraDecoder>((resolve) => (finish = resolve))) });
    render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    const button = screen.getByTestId("camera-decoder-fetch");
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() => expect(screen.getByTestId("camera-decoder-fetch").textContent).toBe(H.camera.fetching));
    expect((screen.getByTestId("camera-decoder-fetch") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("camera-decoder-fetch"));
    expect(act.fetch).toHaveBeenCalledTimes(1);
    finish(decoder("ready"));
    await waitFor(() => expect(screen.getByTestId("camera-decoder-state").dataset.status).toBe("ready"));
    expect(act.fetch).toHaveBeenCalledTimes(1);
  });

  it("says that Cisco's licence page could not be opened, with its address from the shell", async () => {
    const answer = { kind: "internal", message: "no browser", next_step: "Open https://www.openh264.org/BINARY_LICENSE.txt in your browser." };
    const act = actions({ licence: vi.fn(() => Promise.reject(answer)) });
    render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    fireEvent.click(screen.getByTestId("camera-licence-page"));
    expect((await screen.findByTestId("camera-licence-page-failed")).textContent).toBe(
      "No browser. Open https://www.openh264.org/BINARY_LICENSE.txt in your browser.",
    );
  });

  it("draws the licence as plain text: markup and links stay literal", () => {
    const outside = "<b>Invented</b> terms, see <a href=\"https://example.invalid/\">here</a> or https://example.invalid/terms";
    render(<CameraCardView camera={OFF} decoder={{ ...decoder("ready"), licence: outside }} provider={PROVIDER} linked actions={actions()} />);
    const text = screen.getByTestId("camera-licence-text");
    expect(text.textContent).toBe(outside);
    expect(text.querySelector("b")).toBeNull();
    expect(text.querySelector("a")).toBeNull();
    expect(screen.getByTestId("camera-licence-fetched").querySelectorAll("a")).toHaveLength(0);
  });

  it("says why a fetch failed and keeps the button", async () => {
    const act = actions({
      fetch: vi.fn(() =>
        Promise.reject({ kind: "invalid_input", message: "Cisco's server sent a file that is not the one Hotend expects, so it was not kept.", next_step: "Try again." }),
      ),
    });
    render(<CameraCardView camera={OFF} decoder={decoder("not_fetched")} provider={PROVIDER} linked actions={act} />);
    fireEvent.click(screen.getByTestId("camera-decoder-fetch"));
    await waitFor(() => expect(screen.getByText(/not the one Hotend expects/)).toBeTruthy());
    expect(screen.getByTestId("camera-decoder-state").dataset.status).toBe("not_fetched");
    expect(screen.getByTestId("camera-decoder-fetch").textContent).toBe(H.camera.fetch);
  });

  it("offers a fetch again for a file that differs, and none for a decoder that is ready", () => {
    const act = actions();
    const { rerender } = render(<CameraCardView camera={OFF} decoder={decoder("differs")} provider={PROVIDER} linked actions={act} />);
    expect(screen.getByTestId("camera-decoder-fetch")).toBeTruthy();
    rerender(<CameraCardView camera={OFF} decoder={decoder("not_available")} provider={PROVIDER} linked actions={act} />);
    expect(screen.queryByTestId("camera-decoder-fetch")).toBeNull();
    rerender(<CameraCardView camera={OFF} decoder={{ ...decoder("ready"), licence: "Invented terms." }} provider={PROVIDER} linked actions={act} />);
    expect(screen.queryByTestId("camera-decoder-fetch")).toBeNull();
    expect(screen.getByTestId("camera-licence-text").textContent).toBe("Invented terms.");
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
      look: null,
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

  it("lists the AI check's readings in the model's words, quoted, and says why a look gave none", () => {
    const looks = [
      {
        outcome: "ok",
        reading: { reading: "worth_a_look", kind: "warping", sentence: "A corner may be lifting." },
        model: "claude-opus-5-5",
        overview_stills: 0,
        at_ms: 1,
      },
      null,
      { outcome: "refused", reading: null, model: "claude-opus-5-5", overview_stills: 0, at_ms: 2 },
    ];
    const base = pictures(3);
    const shown = { ...base, stills: base.stills.map((still, n) => ({ ...still, look: looks[n] ?? null })) };
    render(<CameraStripView pictures={shown} onDelete={() => Promise.resolve()} />);
    const lines = screen.getAllByTestId("camera-look");
    expect(lines.map((line) => line.dataset.reading)).toEqual(["worth_a_look", "refused"]);
    const [seen, refused] = lines;
    expect(seen?.textContent).toContain(`${H.camera.reading.worth_a_look}: ${H.camera.readingKind.warping}`);
    expect(seen?.querySelector("q")?.textContent).toBe("A corner may be lifting.");
    expect(refused?.textContent).toContain(H.camera.lookFailed.refused);
    expect(screen.getByTestId("camera-looks").textContent).toContain(H.camera.lookBy("claude-opus-5-5"));
  });

  it("shows no readings when no still had a look", () => {
    render(<CameraStripView pictures={pictures(2)} onDelete={() => Promise.resolve()} />);
    expect(screen.queryByTestId("camera-looks")).toBeNull();
  });

  it("says when there are none and when the camera rested", () => {
    render(<CameraStripView pictures={pictures(0, true)} onDelete={() => Promise.resolve()} />);
    expect(screen.getByTestId("camera-strip-none").textContent).toBe(H.camera.none);
    expect(screen.getByTestId("camera-rested").textContent).toBe(H.camera.rested);
  });
});

describe("the watch view of a print", () => {
  const frame = (n: number, keyOnly = false) => ({
    width: 1568,
    height: 882,
    preview_png_base64: `d2F0Y2g${n}`,
    taken_at_ms: n * 5_000,
    key_pictures_only: keyOnly,
  });
  const look = {
    sha256: "a".repeat(64),
    width: 1568,
    height: 882,
    moment: "first_layer" as const,
    layer: 2,
    total_layers: 50,
    taken_at_ms: 1,
    preview_png_base64: "c3RpbGw=",
    look: {
      outcome: "ok",
      reading: { reading: "problem", kind: "spaghetti", sentence: "Loose strands by the part." },
      model: "claude-opus-5-5",
      overview_stills: 0,
      at_ms: 2,
    },
  };
  const flush = async () => {
    await act(async () => {
      await Promise.resolve();
    });
  };

  it("is closed by default, refreshes while open with the readings beside it, and stops on close", async () => {
    vi.useFakeTimers({ now: 7_500 });
    let n = 0;
    const take = vi.fn(() => Promise.resolve(frame(++n)));
    render(<CameraWatch ended={false} looks={[look]} take={take} />);
    expect(screen.queryByTestId("camera-watch-view")).toBeNull();
    expect(take).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await flush();
    expect(take).toHaveBeenCalledTimes(1);
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).src).toContain("d2F0Y2g1");
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).alt).toBe(
      H.camera.watchAlt(new Date(5_000).toLocaleTimeString()),
    );
    expect(screen.getByTestId("camera-watch-looks").querySelector("q")?.textContent).toBe("Loose strands by the part.");
    expect(screen.getByTestId("camera-watch-time").textContent).toBe(H.camera.watchTaken(new Date(5_000).toLocaleTimeString(), 2));
    // The next one is asked for as soon as this one came, with a short breath between.
    act(() => vi.advanceTimersByTime(WATCH_LEAST_MS - 1));
    expect(take).toHaveBeenCalledTimes(1);
    await act(async () => {
      vi.advanceTimersByTime(1);
      await Promise.resolve();
    });
    expect(take).toHaveBeenCalledTimes(2);
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).src).toContain("d2F0Y2g2");
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    expect(screen.queryByTestId("camera-watch-view")).toBeNull();
    act(() => vi.advanceTimersByTime(20_000));
    expect(take).toHaveBeenCalledTimes(2);
  });

  it("asks for several pictures a second, one at a time, and no faster than they come", async () => {
    vi.useFakeTimers({ now: 5_000 });
    let out = 0;
    let most = 0;
    let n = 0;
    const take = vi.fn(() => {
      out += 1;
      most = Math.max(most, out);
      return new Promise<ReturnType<typeof frame>>((resolve) =>
        setTimeout(() => {
          out -= 1;
          resolve(frame(++n));
        }, 30),
      );
    });
    render(<CameraWatch ended={false} looks={[]} take={take} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(take.mock.calls.length).toBeGreaterThanOrEqual(12);
    expect(take.mock.calls.length).toBeLessThanOrEqual(14);
    expect(most).toBe(1);
  });

  it("says in one line when only the camera's whole pictures can be shown, and not before", async () => {
    vi.useFakeTimers({ now: 5_000 });
    const take = vi.fn().mockResolvedValueOnce(frame(1)).mockResolvedValue(frame(2, true));
    render(<CameraWatch ended={false} looks={[]} take={take} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await flush();
    expect(screen.queryByTestId("camera-watch-key-only")).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCH_LEAST_MS);
    });
    expect(screen.getByTestId("camera-watch-key-only").textContent).toBe(H.camera.watchKeyOnly);
    expect(screen.queryByTestId("camera-watch-failure")).toBeNull();
  });

  it("keeps the last picture with its age when a refresh fails, and asks again only on Try again", async () => {
    vi.useFakeTimers({ now: 5_000 });
    const take = vi
      .fn()
      .mockResolvedValueOnce(frame(1))
      .mockRejectedValueOnce({ kind: "not_configured", message: "The camera gave no picture: it did not answer.", next_step: "Try again." })
      .mockResolvedValueOnce(frame(2))
      .mockReturnValue(new Promise<never>(() => undefined));
    render(<CameraWatch ended={false} looks={[]} take={take} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await flush();
    await act(async () => {
      vi.advanceTimersByTime(WATCH_LEAST_MS);
      await Promise.resolve();
    });
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).src).toContain("d2F0Y2g1");
    expect(screen.getByTestId("camera-watch-time").textContent).toBe(H.camera.watchTaken(new Date(5_000).toLocaleTimeString(), 0));
    expect(screen.getByTestId("camera-watch-failure").textContent).toBe("The camera gave no picture: it did not answer.");
    act(() => vi.advanceTimersByTime(10_000));
    expect(take).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("camera-watch-time").textContent).toBe(H.camera.watchTaken(new Date(5_000).toLocaleTimeString(), 10));
    fireEvent.click(screen.getByTestId("camera-watch-again"));
    // The last picture stays while the next is on its way.
    expect(screen.queryByTestId("camera-watch-failure")).toBeNull();
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).src).toContain("d2F0Y2g1");
    await flush();
    expect(take).toHaveBeenCalledTimes(3);
    expect((screen.getByTestId("camera-watch-picture") as HTMLImageElement).src).toContain("d2F0Y2g2");
  });

  it("says a picture's age in plain words", () => {
    expect(H.camera.watchTaken("18:02", 0)).toBe("Picture of 18:02, just now.");
    expect(H.camera.watchTaken("18:02", 1)).toBe("Picture of 18:02, 1 second ago.");
    expect(H.camera.watchTaken("18:02", 9)).toBe("Picture of 18:02, 9 seconds ago.");
    expect(H.camera.watchTaken("18:02", 200)).toBe("Picture of 18:02, 3 minutes ago.");
  });

  it("asks for one picture at a time", async () => {
    vi.useFakeTimers();
    const take = vi.fn(() => new Promise<never>(() => undefined));
    render(<CameraWatch ended={false} looks={[]} take={take} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    act(() => vi.advanceTimersByTime(20_000));
    expect(take).toHaveBeenCalledTimes(1);
  });

  it("stops at the print's end and after Hotend was away for a while", async () => {
    vi.useFakeTimers();
    const take = vi.fn(() => Promise.resolve(frame(1)));
    const { rerender } = render(<CameraWatch ended={false} looks={[]} take={take} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await flush();
    act(() => window.dispatchEvent(new Event("blur")));
    act(() => vi.advanceTimersByTime(WATCH_AWAY_MS));
    expect(screen.queryByTestId("camera-watch-view")).toBeNull();
    expect(screen.getByTestId("camera-watch-away").textContent).toBe(H.camera.watchStopped);
    const asked = take.mock.calls.length;
    act(() => vi.advanceTimersByTime(20_000));
    expect(take).toHaveBeenCalledTimes(asked);
    // Opened again, the old picture does not come back: the window kept none.
    const never = vi.fn(() => new Promise<never>(() => undefined));
    rerender(<CameraWatch ended={false} looks={[]} take={never} />);
    fireEvent.click(screen.getByTestId("camera-watch-toggle"));
    await flush();
    expect(screen.queryByTestId("camera-watch-picture")).toBeNull();
    expect(screen.getByText(H.camera.watchWaiting)).toBeTruthy();
    rerender(<CameraWatch ended={false} looks={[]} take={take} />);
    await flush();
    rerender(<CameraWatch ended looks={[]} take={take} />);
    expect(screen.queryByTestId("camera-watch")).toBeNull();
    const atEnd = take.mock.calls.length;
    act(() => vi.advanceTimersByTime(20_000));
    expect(take).toHaveBeenCalledTimes(atEnd);
  });
});
