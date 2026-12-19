// The export window says so when the version's exported files differ from its design.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { ExportPopover } from "@/hotend/TitleBar";
import { designVerdict } from "@/hotend/verdict";
import { VerdictBar } from "@/hotend/VerdictBar";
import type { CheckResult, CoreClient } from "@/lib/core";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";

afterEach(cleanup);

const NUMBER = v2.version.number;

async function open(status: "pass" | "fail", message: string, {
  shownOf = PROJECT, data = {}, answers = {}, verdict = false,
}: { shownOf?: string; data?: CheckResult["data"]; answers?: Partial<CoreClient>; verdict?: boolean } = {}) {
  const held: { store: HotendStore | null } = { store: null };
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      held.store = found;
    }, [found]);
    const state = useHotend((s) => s);
    if (verdict) {
      const shown = designVerdict({ ...state, canTalk: false, now: 0 });
      return shown ? <VerdictBar verdict={shown} onAction={vi.fn()} /> : null;
    }
    return state.project !== null ? (
      <ExportPopover project={{ id: shownOf, name: "Cable box" }} version={NUMBER} trigger={<button>open</button>} />
    ) : null;
  }
  render(
    <MemoryRouter>
      <CoreContext value={cableBoxClient(answers)}>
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
    await held.store?.getState().openProject(PROJECT);
    await settled();
    const checks = [...(v2.result.checks ?? []), { id: "exported_files", status, severity: "error" as const, message, part: null, data }];
    held.store?.setState({ results: { [NUMBER]: { ...v2.result, checks } } });
    await settled();
  });
  await act(async () => {
    fireEvent.click(screen.getByText(verdict ? S.project.exportStep : "open"));
    await settled();
  });
}

const DIFFERS = "The exported files do not match the design. 3MF: the part 'lid' is missing.";

describe("the export window", () => {
  it("says that the files differ, and can still export", async () => {
    await open("fail", DIFFERS);
    expect(screen.getByTestId("export-differs").textContent).toBe(DIFFERS);
    expect((screen.getByTestId("export-go") as HTMLButtonElement).disabled).toBe(false);
  });

  it("defaults to STEP alone and still submits all explicitly chosen formats for verification", async () => {
    const export_run = vi.fn<CoreClient["export_run"]>().mockResolvedValue([
      { format: "step", path: "/exports/model-2.step", sha256: "abc", bytes: 100, part: null },
    ]);
    await open("fail", DIFFERS, {
      data: { formats: { step: "pass", threemf: "fail" } },
      answers: { folder_pick: vi.fn(async () => "/exports"), export_run },
    });
    expect(screen.getByTestId("export-step-status").textContent).toContain(S.proof.viewing.failed);
    expect(screen.getByTestId("export-differs").textContent).toBe(DIFFERS);
    expect(screen.getByText(S.project.exportNames)).toBeTruthy();
    const checked = () => screen.getAllByRole("checkbox").map((box) => box.getAttribute("aria-checked"));
    expect(checked()).toEqual(["true", "false", "false"]);
    await act(async () => { fireEvent.click(screen.getByTestId("export-go")); });
    expect(export_run).toHaveBeenCalledWith(PROJECT, NUMBER, ["step"], null, "/exports");
    expect(screen.getByTestId("exported-files").textContent).toBe("model-2.step");
    fireEvent.click(screen.getByRole("checkbox", { name: /3MF/ }));
    await act(async () => { fireEvent.click(screen.getByTestId("export-go")); });
    expect(export_run).toHaveBeenLastCalledWith(PROJECT, NUMBER, ["step", "3mf"], null, "/exports");
  });

  it("the verdict requests STEP alone and shows a fresh verification failure without claiming success", async () => {
    const export_run = vi.fn<CoreClient["export_run"]>().mockRejectedValue({
      kind: "engine", code: "check_error", message: "STEP recheck failed.", next_step: "Review the model.",
    });
    await open("fail", DIFFERS, {
      data: { formats: { step: "pass", threemf: "unverified" }, could_not_run: true },
      answers: { folder_pick: vi.fn(async () => "/exports"), export_run },
      verdict: true,
    });
    expect(screen.getByTestId("export-step-status").textContent).toContain(S.proof.viewing.unverified);
    expect(screen.getByText(S.proof.stepScope)).toBeTruthy();
    expect(screen.getByText(S.project.stepRecheck)).toBeTruthy();
    expect(screen.queryByRole("checkbox")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByTestId("export-go")); });
    expect(export_run).toHaveBeenCalledWith(PROJECT, NUMBER, ["step"], null, "/exports");
    expect(screen.getByText("STEP recheck failed.")).toBeTruthy();
    expect(screen.queryByTestId("exported")).toBeNull();
  });

  it("reads the Home card's own project and version before choosing default formats", async () => {
    const base = cableBoxClient();
    const version_get = vi.fn<CoreClient["version_get"]>(async (id, version) => {
      const detail = await base.version_get(id, version);
      if (id !== "another") return detail;
      const row: CheckResult = {
        id: "exported_files", status: "fail", severity: "error", part: null, message: DIFFERS,
        data: { formats: { step: "pass", threemf: "fail" } },
      };
      return { ...detail, result: { ...detail.result, checks: [row] } };
    });
    await open("pass", "ok", { shownOf: "another", answers: { version_get } });
    expect(version_get).toHaveBeenCalledWith("another", NUMBER);
    expect(screen.getByTestId("export-step-status").textContent).toContain(S.proof.viewing.failed);
    expect(screen.getAllByRole("checkbox").map((box) => box.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
  });

  it("says nothing when they match, or of another project than the open one", async () => {
    await open("pass", "ok");
    expect(screen.queryByTestId("export-differs")).toBeNull();
    cleanup();
    await open("fail", DIFFERS, { shownOf: "another" });
    expect(screen.getByTestId("export-go")).toBeTruthy();
    expect(screen.queryByTestId("export-differs")).toBeNull();
  });
});
