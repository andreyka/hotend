import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { PreparePanel } from "@/hotend/inspector/PreparePanel";
import { Proof } from "@/hotend/inspector/Proof";
import { canSplitForPrint } from "@/hotend/proof";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { dotName, versionLabel } from "@/hotend/versions";
import type { CoreClient, EngineResult, Project } from "@/lib/core";

import { cableBoxClient, detail, PROJECT, settled, v1, v2 } from "./cable-box";

afterEach(cleanup);

const oversized: EngineResult = {
  ...v2.result,
  status: "check_error",
  parts: v2.result.parts?.slice(0, 1),
  checks: v2.result.checks?.filter((row) => row.part === "box")
    .map((row) => row.id === "fits_build_volume" ? { ...row, status: "fail" } : row),
};
const copy: Project = { ...detail.project, id: "split", active_chat: "split", current_version: 1 };

async function open(stage: "design" | "prepare", split: CoreClient["project_split_for_print"]) {
  const client = cableBoxClient({ project_split_for_print: split });
  const plain = client.version_get;
  client.version_get = vi.fn(async (project, number) => {
    const version = await plain(project, number);
    return number === 2 ? { ...version, result: oversized } : version;
  });
  let store!: HotendStore;
  function Source() {
    store = useHotendStore();
    const result = useHotend((state) => state.results[2]);
    return stage === "design" ? <Proof result={result} /> : <PreparePanel />;
  }
  function Destination() {
    return <p>{useLocation().pathname}</p>;
  }
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <HostProvider>
          <HotendProvider>
            <Routes>
              <Route path="/" element={<Source />} />
              <Route path="/hotend/p/:project/design" element={<Destination />} />
            </Routes>
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await store.getState().openProject(PROJECT);
    await settled();
  });
  return { store, client };
}

describe("split copy", () => {
  it("requires a single checked solid and printer size as the only failure", () => {
    expect(canSplitForPrint(oversized)).toBe(true);
    expect(canSplitForPrint(v1.result)).toBe(false);
    expect(canSplitForPrint({ ...oversized, parts: v2.result.parts })).toBe(false);
    expect(canSplitForPrint({ ...oversized, parts: oversized.parts?.map((part) => ({ ...part, solids: 2 })) })).toBe(false);
    const checks = oversized.checks ?? [];
    expect(canSplitForPrint({ ...oversized, checks: checks.filter((row) => row.id !== "valid_solid") })).toBe(false);
    expect(canSplitForPrint({ ...oversized, checks: checks.filter((row) => row.id !== "fits_build_volume") })).toBe(false);
    expect(canSplitForPrint({ ...oversized, checks: checks.map((row) => ({ ...row, data: { could_not_run: true } })) })).toBe(false);
    expect(canSplitForPrint({ ...oversized, checks: [...checks, ...(v1.result.checks ?? [])] })).toBe(false);
  });

  it.each(["design", "prepare"] as const)("creates a separate project from %s only on demand, then opens Design", async (stage) => {
    let finish!: (value: Project) => void;
    const pending = new Promise<Project>((resolve) => { finish = resolve; });
    const { client } = await open(stage, vi.fn().mockReturnValue(pending));
    expect(client.project_split_for_print).not.toHaveBeenCalled();
    expect(screen.getByText(S.split.limits)).toBeTruthy();
    const button = screen.getByRole("button", { name: S.split.create }) as HTMLButtonElement;
    fireEvent.click(button);
    expect(button.disabled).toBe(true);
    expect(button.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(button);
    expect(client.project_split_for_print).toHaveBeenCalledExactlyOnceWith(PROJECT, 2);
    await act(async () => {
      finish(copy);
      await settled();
    });
    expect(screen.getByText("/hotend/p/split/design")).toBeTruthy();
    for (const command of [client.message_send, client.model_build, client.slice_run, client.print_propose, client.print_confirm]) {
      expect(command).not.toHaveBeenCalled();
    }
  });

  it("keeps the source open after a refusal and allows a retry", async () => {
    const error = { kind: "invalid_input", message: "Cannot split this solid.", next_step: "Review the cut." };
    const { store } = await open("prepare", vi.fn().mockRejectedValue(error));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: S.split.create }));
      await settled();
    });
    expect(store.getState().project?.project.id).toBe(PROJECT);
    expect(store.getState().error).toEqual(error);
    expect((screen.getByRole("button", { name: S.split.create }) as HTMLButtonElement).disabled).toBe(false);
  });

  it.each(["design", "prepare"] as const)("keeps the seam advisory on edited copies in %s", async (stage) => {
    const { store } = await open(stage, vi.fn());
    const seed = { ...v1.version, origin: "print_variant" };
    act(() => store.setState({
      project: { ...detail, versions: [seed, v2.version] },
      results: { 1: v2.result, 2: v2.result },
    }));
    expect(screen.getByText(S.split.derived)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.split.create })).toBeNull();
    act(() => store.setState({ project: { ...detail, chat: { ...detail.chat, current_version: 1 }, versions: [seed, v2.version] } }));
    expect(screen.getByText(S.split.limits)).toBeTruthy();
  });

  it("identifies the split copy in the version marker and rail", () => {
    const variant = { ...v1.version, origin: "print_variant", note: "Split copy from a panel v2." };
    expect(versionLabel(variant, null)).toBe("v1 · Split copy");
    expect(dotName(variant, undefined)).toBe("Version 1, split copy");
  });
});
