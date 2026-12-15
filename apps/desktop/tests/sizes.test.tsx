// The parameter control (DESIGN_SPEC 5.3, 6.1): a field and a slider with the range, the
// unit and where the number comes from; one rebuild per committed value.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider } from "@/host/core-context";
import type { ApiError, BuildReport, CheckResult, ShellEvent } from "@/lib/core";
import { HotendProvider, useHotend, useHotendStore } from "@/hotend/context";
import { Sizes } from "@/hotend/inspector/Sizes";
import { requirementReview, sourceName } from "@/hotend/requirements";
import { proofOf } from "@/hotend/proof";
import type { HotendStore } from "@/hotend/store";
import { S } from "@/hotend/strings";
import { useStudioUi } from "@/hotend/ui";

import { cableBoxClient, PROJECT, settled, v2 } from "./cable-box";
import type { FakeClient } from "./fake-client";

afterEach(() => {
  cleanup();
  useStudioUi.getState().reset();
});

function Panel({ grab }: { grab(store: HotendStore): void }) {
  const store = useHotendStore();
  useEffect(() => {
    grab(store);
  }, [grab, store]);
  const current = useHotend((state) => state.project?.project.current_version ?? null);
  const look = useHotend((state) => state.look);
  const result = useHotend((state) => (current === null ? undefined : state.results[look ?? current]));
  return current === null ? null : <Sizes result={result} readOnly={look} />;
}

async function open(client: FakeClient): Promise<HotendStore> {
  let store: HotendStore | null = null;
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <HostProvider>
          <HotendProvider>
            <Panel
              grab={(found) => {
                store = found;
              }}
            />
          </HotendProvider>
        </HostProvider>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(async () => {
    await settled();
    await (store as HotendStore | null)?.getState().openProject(PROJECT);
    await settled();
  });
  if (!store) throw new Error("the store was not created");
  return store;
}

const row = (name: string) => screen.getByTestId(`size-${name}`);
const field = (name: string) => row(name).querySelector<HTMLInputElement>('input[inputmode], input[type="text"]') as HTMLInputElement;

describe("a size the maker chooses", () => {
  it("shows its value, unit and range, and marks the built value on the track", async () => {
    await open(cableBoxClient());
    expect(row("height").textContent).toContain("Height");
    expect(field("height").value).toBe("40");
    expect(row("height").textContent).toContain("mm");
    expect(row("height").textContent).toContain("26 to 80");
    const slider = row("height").querySelector('input[type="range"]') as HTMLInputElement;
    expect(slider.getAttribute("aria-label") ?? slider.closest("[aria-label]")?.getAttribute("aria-label")).toBe("Height");
    expect([slider.min, slider.max]).toEqual(["26", "80"]);
    // The hollow tick marks the built value only while the thumb is somewhere else: under
    // the thumb it read as a stray ring.
    expect(screen.queryByTestId("tick-height")).toBeNull();
    expect(row("wall").textContent).toContain("1.6 to 3");
  });

  it("marks the built value on the track while another value is being built", async () => {
    const parameter_set = vi.fn(() => new Promise<BuildReport>(() => undefined));
    const store = await open(cableBoxClient({ parameter_set }));
    act(() => {
      store.getState().setSize("height", 80);
    });
    expect(parseFloat(screen.getByTestId("tick-height").style.left)).toBeCloseTo(25.93, 1);
  });

  it("shows the estimate and lets the maker print without measuring", async () => {
    await open(cableBoxClient());
    // The first row is the first thing Hotend asked about, and it is open.
    expect(screen.getByTestId("measure-width").textContent).toContain("Estimate");
    expect(screen.getByTestId("use-measurement-width")).toBeTruthy();
    // It says what to measure, in the window's words.
    expect(screen.getByTestId("measure-ask-width").textContent).toBe(
      "For the item inside the box, use the long side, left to right (120 mm now) at its widest. Hotend adds the wall around it.",
    );
    expect(screen.getByTestId("sizes").textContent).toContain("Estimates");
    expect(screen.getByTestId("sizes").textContent).toContain("You can print with estimates. Fit may vary.");
    expect(screen.getByTestId("sizes").textContent).toContain("Your choices");
  });

  it("rebuilds a changed estimate only on request and keeps its guessed source without a key or chat turn", async () => {
    const settings = await cableBoxClient().settings_get();
    const client = cableBoxClient({
      message_send: vi.fn(),
      settings_get: vi.fn().mockResolvedValue({ ...settings, provider: { kind: "openai", model: "offline" } }),
      provider_key_status: vi.fn().mockResolvedValue(false),
    });
    const store = await open(client);
    expect(screen.getByTestId<HTMLButtonElement>("use-measurement-width").disabled).toBe(true);
    const input = screen.getByTestId("measure-width").querySelector("input") as HTMLInputElement;
    expect(screen.queryByTestId("update-estimate-width")).toBeNull();
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "127" } });
    fireEvent.blur(input);
    expect(screen.getByTestId("measure-width").textContent).toContain("The model still uses 120 mm");
    expect(client.parameter_set).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Update estimate" }));
      await settled();
      await settled();
    });
    expect(client.parameter_set).toHaveBeenCalledExactlyOnceWith(PROJECT, PROJECT, "width", 127);
    expect(client.message_send).not.toHaveBeenCalled();
    const state = store.getState();
    expect(state.project?.project.current_version).toBe(3);
    expect(state.results[3]?.param_specs?.width?.provenance).toBe("guessed");
    expect(proofOf(state.results[3]).guesses.find((guess) => guess.param === "width")?.value).toBe("127 mm");
    expect(screen.queryByTestId("update-estimate-width")).toBeNull();
  });

  it("keeps the saved estimate if a new value violates a check", async () => {
    const client = cableBoxClient({ parameter_set: vi.fn().mockResolvedValue({
      version: null, result: { ...v2.result, status: "model_error", error: { message: "The wall needs more room." } },
    }) });
    const store = await open(client);
    const input = screen.getByTestId("measure-width").querySelector("input") as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "61" } });
    fireEvent.blur(input);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Update estimate" }));
      await settled();
    });
    expect(screen.getByTestId("estimate-refused").textContent).toContain("The wall needs more room. Still at 120 mm");
    expect(store.getState().project?.project.current_version).toBe(2);
    expect(client.message_send).not.toHaveBeenCalled();
  });

  it("keeps requirement evidence and input provenance separate and shows changes after reopening", async () => {
    const client = cableBoxClient();
    const store = await open(client);
    fireEvent.click(screen.getByRole("button", { name: /requirements ·/ }));
    const inside = screen.getByTestId("requirement-holds_power_strip");
    expect(inside.textContent).toContain("Uses an estimate");
    expect(inside.textContent).toContain("Inside width · 120 mm · Estimate");
    expect(inside.textContent).toContain("Height · 40 mm · Design choice");
    expect(screen.getByTestId("requirement-lid_snaps").textContent).toContain("Try the fit gauge");
    fireEvent.click(screen.getByRole("button", { name: "Review Inside depth" }));
    expect(screen.getByTestId("measure-depth").querySelector("input")).toBe(document.activeElement);
    await act(async () => {
      store.getState().setSize("height", 46);
      await settled();
      await settled();
    });
    const changes = screen.getByTestId("requirement-changes");
    expect(changes.textContent).toContain("Changes since v2");
    expect(changes.textContent).toContain("40 mm · Design choice → 46 mm · Design choice");
    cleanup();
    await open(client);
    fireEvent.click(screen.getByRole("button", { name: /requirements ·/ }));
    expect(screen.getByTestId("requirement-changes").textContent).toContain("46 mm · Design choice");
  });

  it("tracks a target or evidence change even when a size stays exactly the same", () => {
    const spec = v2.result.param_specs?.width;
    if (!spec) throw new Error("missing width");
    const result = (digest: string, provenance: string) => ({
      ...v2.result, param_specs: { ...v2.result.param_specs, width: { ...spec, provenance } },
      checks: (v2.result.checks ?? []).map((check) => check.id !== "contract" ? check :
        { ...check, data: { ...(check.data as object), target_sha256: digest } }),
    });
    const review = requirementReview(result("new", "measured"), [], result("old", "guessed"));
    expect(review.changes).toContainEqual({ label: "holds power strip", detail: "Target changed" });
    expect(review.changes).toContainEqual({ label: "Inside width", detail: "120 mm · Estimate → 120 mm · Measured input" });
    const inside = review.entries.find((entry) => entry.id === "holds_power_strip");
    expect(inside?.inputs.filter((input) => input.measure).map((input) => input.size.name)).toEqual(["depth"]);
    expect(sourceName("web", "r1")).toBe("From the web · r1");
    expect(sourceName("derived")).toBe("Calculated value");
    expect(sourceName("calibrated")).toBe("From your printer");
    expect(sourceName("standard")).toBe("Standard part");
    expect(sourceName("unknown")).toBe("Source not recorded");
  });

  it("keeps an attempted rule conflict out of saved proof and never applies a suggestion", async () => {
    const rule: CheckResult = {
      id: "design_laws", status: "fail", severity: "error", message: "The flange needs more room.", part: null,
      data: { law: "flange_room", expression: "height >= 42", unit: "mm", params: ["height"],
        current_met: false, left: 38, right: 42, range: "counterexample", suggestion: { height: 42 } },
    };
    const parameter_set = vi.fn(() => Promise.resolve({
      version: null, result: { ...v2.result, status: "model_error" as const, checks: [rule],
        error: { type: "LawError", message: rule.message, line: null, traceback: "" } },
    }));
    const store = await open(cableBoxClient({ parameter_set }));
    await act(async () => {
      store.getState().setSize("height", 38);
      await settled();
    });
    expect(screen.getByTestId("size-refused").textContent).toContain("Still at 40 mm");
    expect(screen.getByTestId("rule-evidence").textContent).toContain("Left side 38 mm · Right side 42 mm");
    expect(screen.getByTestId("rule-evidence").textContent).toContain("Possible inputs to rebuild and check · Height = 42 mm");
    fireEvent.click(screen.getByRole("button", { name: "Inspect Height" }));
    expect(parameter_set).toHaveBeenCalledTimes(1);
    expect(store.getState().project?.project.current_version).toBe(2);
    expect(proofOf(store.getState().results[2]).blocking).toBe(0);
    expect(field("height").value).toBe("40");
    await act(async () => { await store.getState().lookAt(1); });
    expect(screen.queryByTestId("rule-evidence")).toBeNull();
    expect(screen.queryByTestId("size-refused")).toBeNull();
  });

  it("explains a refused CAD rounding error without a generic solver warning", async () => {
    const rule: CheckResult = {
      id: "design_laws", status: "fail", severity: "error", message: "Rebuild refused.", part: null,
      data: { law: "third_height", expression: "third * 3 == height", unit: "mm", params: ["height"],
        current_met: false, cad_precision: false, left: 38, right: 38, range: "unknown" },
    };
    const store = await open(cableBoxClient({ parameter_set: vi.fn().mockResolvedValue({
      version: null, result: { ...v2.result, status: "model_error", checks: [rule],
        error: { type: "LawError", message: rule.message, line: null, traceback: "" } },
    }) }));
    await act(async () => {
      store.getState().setSize("height", 38);
      await settled();
    });
    const alert = screen.getByTestId("size-refused").closest("[role=alert]");
    expect(alert?.textContent).toContain(S.rules.precision);
    expect(alert?.textContent).not.toContain(S.rules.unresolved);
    expect(field("height").value).toBe("40");
  });

  it("still blocks on a failed motion check", () => {
    const proof = proofOf({ ...v2.result, checks: [{ id: "motion", status: "fail", severity: "error",
      message: "The lid hits the enclosure.", part: "lid", data: {} }] });
    expect(proof.blocking).toBe(1);
    expect(proof.firstProblem?.title).toContain("lid hits");
  });

  it("does not accept an unrelated new version as proof of a measurement", async () => {
    const client = cableBoxClient({ message_send: vi.fn().mockResolvedValue({ run_id: "measurement" }) });
    const store = await open(client);
    await act(async () => {
      await store.getState().sendMessage("I measured width.", { name: "width", value: 120 });
      await client.parameter_set(PROJECT, PROJECT, "height", 46);
      store.getState().receive({ channel: "run", run_id: "measurement", project_id: PROJECT, chat_id: PROJECT,
        event: { kind: "finished", stop_reason: "done", error: null } });
      await settled();
      await settled();
    });
    expect(screen.getByTestId("not-applied").textContent).toContain("source is still unconfirmed");
  });

  it("rebuilds once when a typed value is committed, and shows the new version's value", async () => {
    const client = cableBoxClient();
    const store = await open(client);
    await act(async () => {
      fireEvent.focus(field("height"));
      fireEvent.change(field("height"), { target: { value: "46" } });
      fireEvent.blur(field("height"));
      await settled();
      await settled();
    });
    expect(client.parameter_set).toHaveBeenCalledTimes(1);
    expect(client.parameter_set).toHaveBeenCalledWith(PROJECT, PROJECT, "height", 46);
    expect(store.getState().project?.project.current_version).toBe(3);
    expect(field("height").value).toBe("46");
    expect(row("height").getAttribute("data-busy")).toBeNull();
  });

  it("does not rebuild with a typed value outside the range, and says the range", async () => {
    const client = cableBoxClient();
    await open(client);
    await act(async () => {
      fireEvent.focus(field("wall"));
      fireEvent.change(field("wall"), { target: { value: "9" } });
      fireEvent.blur(field("wall"));
      await settled();
      await settled();
    });
    // 9 is not silently turned into 3 and built: the maker asked for 9.
    expect(client.parameter_set).not.toHaveBeenCalled();
    expect(field("wall").value).toBe("9");
    expect(field("wall").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByTestId("size-beyond").textContent).toBe("Wall thickness goes from 1.6 to 3 mm. Ask Hotend if you need more.");
    // A value inside the range clears it and rebuilds.
    await act(async () => {
      fireEvent.focus(field("wall"));
      fireEvent.change(field("wall"), { target: { value: "2.4" } });
      fireEvent.blur(field("wall"));
      await settled();
      await settled();
    });
    expect(screen.queryByTestId("size-beyond")).toBeNull();
    expect(client.parameter_set).toHaveBeenCalledWith(PROJECT, PROJECT, "wall", 2.4);
  });

  it("hints that a measurement outside a guessed size's range is Hotend's choice, builds nothing, and can still ask Hotend", async () => {
    const message_send = vi.fn().mockResolvedValue({ run_id: "r1" });
    const client = cableBoxClient({ message_send });
    await open(client);
    const input = screen.getByTestId("measure-width").querySelector("input") as HTMLInputElement;
    await act(async () => {
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value: "250" } });
      fireEvent.blur(input);
      await settled();
    });
    const hint = screen.getByTestId("measure-beyond-width");
    expect(hint.textContent).toBe(
      "The estimate range is 60 to 200 mm. Ask Hotend to widen it or use your measurement.",
    );
    // A hint, not a refusal: the ask's caption style, no alert.
    expect(hint.getAttribute("role")).toBeNull();
    expect(hint.className).toContain("text-app-text-2");
    expect(hint.className).not.toContain("text-app-fail");
    expect(screen.queryByTestId("size-beyond")).toBeNull();
    for (const word of [/will fit/i, /\bfine\b/i, /\bok\b/i, /\bsafe\b/i]) {
      expect(hint.textContent).not.toMatch(word);
    }
    // Nothing is built from the window; the measurement can still go to Hotend.
    expect(client.parameter_set).not.toHaveBeenCalled();
    expect(screen.getByTestId<HTMLButtonElement>("update-estimate-width").disabled).toBe(true);
    expect(message_send).not.toHaveBeenCalled();
    expect((screen.getByTestId("use-measurement-width") as HTMLButtonElement).disabled).toBe(false);
    // Back inside the range, the sentence goes.
    await act(async () => {
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value: "185" } });
      fireEvent.blur(input);
      await settled();
    });
    expect(screen.queryByTestId("measure-beyond-width")).toBeNull();
  });

  it("writes a range in degrees with no space before the sign", () => {
    expect(S.sizes.beyondGuess("12.5", "45", "°")).toBe(
      "The estimate range is 12.5 to 45°. Ask Hotend to widen it or use your measurement.",
    );
    expect(S.sizes.outOfRange("Angle", "0", "60", "°")).toBe("Angle goes from 0 to 60°. Ask Hotend if you need more.");
    expect(S.sizes.outOfRange("Slots", "1", "5", "")).toBe("Slots goes from 1 to 5. Ask Hotend if you need more.");
  });

  it("says that the computer failed, not the size, when the rebuild could not run", async () => {
    const sandbox: ApiError = {
      kind: "engine",
      code: "sandbox_unavailable",
      message: "The sandbox cannot be set up on this computer.",
      next_step: "Open Settings, This computer, and follow the steps there.",
    } as ApiError;
    const store = await open(cableBoxClient({ parameter_set: vi.fn(() => Promise.reject(sandbox)) }));
    await act(async () => {
      store.getState().setSize("wall", 2.8);
      await settled();
      await settled();
    });
    expect(store.getState().refused).toBeNull();
    expect(screen.queryByTestId("size-refused")).toBeNull();
    const card = screen.getByTestId("size-rebuild-error");
    expect(card.textContent).toContain("Wall thickness 2.8 mm was not built. Still at 2 mm.");
    expect(card.textContent).toContain("The sandbox cannot be set up on this computer.");
    expect(card.textContent).toContain("Open Settings, This computer, and follow the steps there.");
    expect(screen.getByRole("button", { name: "Open This computer" })).toBeTruthy();
  });

  it("refuses a measurement of 0 or less", async () => {
    const message_send = vi.fn().mockResolvedValue({ run_id: "r1" });
    await open(cableBoxClient({ message_send }));
    const input = screen.getByTestId("measure-width").querySelector("input") as HTMLInputElement;
    await act(async () => {
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value: "-5" } });
      fireEvent.blur(input);
      await settled();
    });
    expect((screen.getByTestId("use-measurement-width") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("measure-wrong").textContent).toBe("A measurement is more than 0.");
    expect(message_send).not.toHaveBeenCalled();
  });

  it("says when a measurement was not applied, with the model's value back in the field", async () => {
    const message_send = vi.fn().mockResolvedValue({ run_id: "r1" });
    const store = await open(cableBoxClient({ message_send }));
    const finished: ShellEvent = { channel: "run", run_id: "r1", project_id: PROJECT, chat_id: PROJECT, event: { kind: "finished", stop_reason: "done", error: null } };
    await act(async () => {
      await store.getState().sendMessage("I measured Inside width: 185 mm. Use this value and mark it as measured.", { name: "width", value: 185 });
      store.getState().receive(finished);
      await settled();
      await settled();
    });
    // The run ended without a new version: the part is still 120 mm wide.
    expect(store.getState().notApplied).toEqual({ name: "width", value: 185 });
    const note = screen.getByTestId("not-applied");
    expect(note.textContent).toContain("Not applied: the part is still 120 mm. Send it again or ask Hotend why.");
    expect((screen.getByTestId("measure-width").querySelector("input") as HTMLInputElement).value).toBe("120");
    expect(screen.getByRole("button", { name: "Send again" })).toBeTruthy();
  });

  it("shows the busy state while the part rebuilds and the reason when it does not build", async () => {
    let release: (report: BuildReport) => void = () => undefined;
    const parameter_set = vi.fn(
      () =>
        new Promise<BuildReport>((resolve) => {
          release = resolve;
        }),
    );
    const store = await open(cableBoxClient({ parameter_set }));
    act(() => {
      store.getState().setSize("height", 80);
    });
    expect(row("height").getAttribute("data-busy")).toBe("true");
    expect(field("height").value).toBe("80");
    await act(async () => {
      release({
        version: null,
        result: { ...v2.result, status: "model_error", error: { type: "ValueError", message: "The lid no longer fits.", line: 1, traceback: "" } },
      });
      await settled();
    });
    expect(row("height").getAttribute("data-busy")).toBeNull();
    expect(field("height").value).toBe("40");
    expect(screen.getByTestId("size-refused").textContent).toBe("Height 80 mm does not build: The lid no longer fits. Still at 40 mm.");
  });

  it("is read-only, with the reason, while an older version is on the stage", async () => {
    const store = await open(cableBoxClient());
    await act(async () => {
      await store.getState().lookAt(1);
      await settled();
    });
    expect(field("wall").value).toBe("1");
    expect(field("wall").disabled).toBe(true);
    expect((row("wall").querySelector('input[type="range"]') as HTMLInputElement).disabled).toBe(true);
  });
});
