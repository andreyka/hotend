// The export window says so when the version's exported files differ from its design.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import type { HotendStore } from "@/hotend/store";
import { ExportPopover } from "@/hotend/TitleBar";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";

afterEach(cleanup);

const NUMBER = v2.version.number;

async function open(status: "pass" | "fail", message: string, shownOf = PROJECT): Promise<void> {
  const held: { store: HotendStore | null } = { store: null };
  function Grab() {
    const found = useHotendStore();
    useEffect(() => {
      held.store = found;
    }, [found]);
    return useHotend((s) => s.project !== null) ? (
      <ExportPopover project={{ id: shownOf, name: "Cable box" }} version={NUMBER} trigger={<button>open</button>} />
    ) : null;
  }
  render(
    <MemoryRouter>
      <CoreContext value={cableBoxClient({})}>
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
    const checks = [...(v2.result.checks ?? []), { id: "exported_files", status, severity: "error" as const, message, part: null, data: {} }];
    held.store?.setState({ results: { [NUMBER]: { ...v2.result, checks } } });
    await settled();
  });
  await act(async () => {
    fireEvent.click(screen.getByText("open"));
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

  it("says nothing when they match, or of another project than the open one", async () => {
    await open("pass", "ok");
    expect(screen.queryByTestId("export-differs")).toBeNull();
    cleanup();
    await open("fail", DIFFERS, "another");
    expect(screen.getByTestId("export-go")).toBeTruthy();
    expect(screen.queryByTestId("export-differs")).toBeNull();
  });
});
