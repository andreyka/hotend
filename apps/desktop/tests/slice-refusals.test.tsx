// A slice that was refused for a reason the person can act on: plain words, one button that
// leads to the right place, and the core's code only behind "Details".
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { Printer } from "@/host/Settings";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { PreparePanel } from "@/hotend/inspector/PreparePanel";
import type { HotendState, HotendStore } from "@/hotend/store";

import { cableBoxClient, PROJECT, settled } from "./cable-box";

afterEach(cleanup);

function Where() {
  const location = useLocation();
  return <p data-testid="where">{`${location.pathname} ${JSON.stringify(location.state)}`}</p>;
}

/** Shows Prepare with a slice that failed with `code`. */
async function refused(code: string, message: string, next_step: string) {
  let store: HotendStore | null = null;
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      store = found;
    }, [found]);
    return useHotend((s) => s.project !== null) ? <PreparePanel /> : null;
  }
  render(
    <MemoryRouter initialEntries={["/"]}>
      <CoreContext value={cableBoxClient({})}>
        <HostProvider>
          <HotendProvider>
            <Routes>
              <Route path="/" element={<Grab />} />
              <Route path="/settings/*" element={<Where />} />
            </Routes>
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await (store as HotendStore | null)?.getState().openProject(PROJECT);
    await settled();
    const sliceError = { kind: "slicer", code, message, next_step } as unknown as HotendState["sliceError"];
    (store as HotendStore | null)?.setState({ slice: null, preparation: null, sliceError });
    await settled();
  });
  return screen.getByTestId("slice-summary");
}

async function click(element: HTMLElement) {
  await act(async () => {
    fireEvent.click(element);
    await settled();
  });
}

describe("a slice refused because no build plate is chosen", () => {
  const show = () => refused("bed_type_not_chosen", "no plate type is set for this job", "Pass a plate type.");

  it("says what to do in one plain sentence, without the code or other advice", async () => {
    const summary = await show();
    expect(summary.textContent).toContain("Choose the build plate that is on your printer, then slice again.");
    expect(summary.textContent).not.toContain("bed_type_not_chosen");
    expect(summary.textContent).not.toContain("plate type");
    await click(screen.getByTestId("error-details"));
    expect(screen.getByTestId("error-code").textContent).toBe("bed_type_not_chosen");
  });

  it("leads to the plate in Settings, Printer", async () => {
    await show();
    const button = screen.getByTestId("slice-choose-plate");
    expect(button.textContent).toBe("Choose the build plate");
    await click(button);
    expect(screen.getByTestId("where").textContent).toBe('/settings/printer {"focus":"plate"}');
  });
});

describe("a slice refused because the print profiles cannot be used", () => {
  const show = () => refused("profile_unusable", "the profile reader is missing", "Run Hotend's Setup again.");

  it("says it plainly with the core's next step, and keeps the rest behind Details", async () => {
    const summary = await show();
    expect(summary.textContent).toContain("Hotend cannot use the slicer's print profiles.");
    expect(summary.textContent).toContain("Run Hotend's Setup again.");
    expect(summary.textContent).not.toContain("profile_unusable");
    expect(summary.textContent).not.toContain("the profile reader is missing");
    await click(screen.getByTestId("error-details"));
    expect(screen.getByTestId("error-code").textContent).toBe("the profile reader is missingprofile_unusable");
  });

  it("leads to the health check of this computer", async () => {
    await show();
    await click(screen.getByTestId("slice-check-computer"));
    expect(screen.getByTestId("where").textContent).toBe("/settings/computer null");
  });
});

describe("Settings, Printer", () => {
  const scrolled = vi.fn();

  async function open(state: unknown) {
    scrolled.mockClear();
    Element.prototype.scrollIntoView = function scrollIntoView(this: Element) {
      scrolled(this.id);
    };
    render(
      <MemoryRouter initialEntries={[{ pathname: "/settings/printer", state }]}>
        <CoreContext value={cableBoxClient({})}>
          <HostProvider>
            <HotendProvider>
              <Printer />
            </HotendProvider>
          </HostProvider>
        </CoreContext>
      </MemoryRouter>,
    );
    await act(async () => {
      await settled();
    });
  }

  it("brings the plate into view when it was opened for it, and only then", async () => {
    await open({ focus: "plate" });
    expect(screen.getByTestId("plate-setting").getAttribute("data-focus")).toBe("true");
    expect(scrolled).toHaveBeenCalledWith("plate");
    cleanup();
    await open(null);
    expect(scrolled).not.toHaveBeenCalled();
  });
});
