import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, HostProvider, PendingContext } from "@/host/core-context";
import { HotendProvider } from "@/hotend/context";
import { Home } from "@/hotend/Home";
import { Studio } from "@/hotend/Studio";
import { S } from "@/hotend/strings";
import type { CoreClient, ProjectDetail } from "@/lib/core";

import { cableBoxClient, detail, settled, v1 } from "./cable-box";
import { standInPending } from "./fake-pending";

// WebGL does not run in the DOM test environment. Keep the real route, chat and store.
vi.mock("@/hotend/Stage", () => ({ Stage: () => null }));
afterEach(cleanup);

const project = { ...detail.project, name: "Bracket", current_version: 1 };
const chat = { ...detail.chat, current_version: 1 };
const imported: ProjectDetail = {
  ...detail, chat, project, chats: [chat], line: [1], transcript: [],
  versions: [{ ...v1.version, origin: "import_step", note: "Original STEP" }],
};

async function openHome(answers: Partial<CoreClient>) {
  const client = cableBoxClient({
    projects_list: vi.fn().mockResolvedValue([]),
    project_get: vi.fn().mockResolvedValue(imported),
    ...answers,
  });
  render(
    <MemoryRouter>
      <CoreContext value={client}>
        <PendingContext value={standInPending({ snapshots_list: vi.fn().mockResolvedValue([]) })}>
          <HostProvider>
            <HotendProvider>
              <Routes>
                <Route path="/" element={<Home />} />
                <Route path="/hotend/p/:project/:stage" element={<Studio />} />
              </Routes>
            </HotendProvider>
          </HostProvider>
        </PendingContext>
      </CoreContext>
    </MemoryRouter>,
  );
  await act(settled);
  return client;
}

const request = "Widen the slot a little";
async function chooseStep() {
  fireEvent.change(screen.getByTestId("home-prompt"), { target: { value: request } });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: S.home.importStep }));
    await settled();
  });
}

describe("native STEP import", () => {
  it("opens the imported version with a draft and waits for the maker to send it", async () => {
    const client = await openHome({ project_import_step: vi.fn().mockResolvedValue(project) });
    await chooseStep();
    expect(client.project_import_step).toHaveBeenCalledWith();
    expect(client.project_create).not.toHaveBeenCalled();
    expect(screen.getByText(S.talk.importedStep)).toBeTruthy();
    expect(screen.getByTestId("marker-1").textContent).toContain(S.marker.imported);
    expect((document.getElementById("hotend-composer") as HTMLTextAreaElement).value).toBe(request);
    expect(client.message_send).not.toHaveBeenCalled();
  });

  it("opens without a description and allows only one pending import", async () => {
    let complete!: (value: typeof project) => void;
    const wait = new Promise<typeof project>((resolve) => { complete = resolve; });
    const client = await openHome({ project_import_step: vi.fn().mockReturnValue(wait) });
    const button = screen.getByRole("button", { name: S.home.importStep }) as HTMLButtonElement;
    fireEvent.click(button);
    expect(button.disabled).toBe(true);
    expect(button.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(button);
    expect(client.project_import_step).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("step-intro")).toBeNull();
    await act(async () => {
      complete(project);
      await settled();
    });
    expect(screen.getByText(S.talk.importedStep)).toBeTruthy();
    expect((document.getElementById("hotend-composer") as HTMLTextAreaElement).value).toBe("");
    expect(client.message_send).not.toHaveBeenCalled();
  });

  it("keeps the home draft and creates nothing after cancel", async () => {
    const client = await openHome({ project_import_step: vi.fn().mockResolvedValue(null) });
    await chooseStep();
    expect((screen.getByTestId("home-prompt") as HTMLTextAreaElement).value).toBe(request);
    expect(screen.queryByTestId("step-intro")).toBeNull();
    expect(client.project_create).not.toHaveBeenCalled();
    expect(client.project_get).not.toHaveBeenCalled();
    expect(client.message_send).not.toHaveBeenCalled();
  });

  it("keeps a failed import out of the studio and shows the refusal", async () => {
    const failure = { kind: "invalid_input", message: "No STEP solid found.", next_step: "Choose a solid." };
    const client = await openHome({ project_import_step: vi.fn().mockRejectedValue(failure) });
    await chooseStep();
    expect(screen.getByText(failure.message)).toBeTruthy();
    expect(screen.queryByTestId("step-intro")).toBeNull();
    expect(client.project_get).not.toHaveBeenCalled();
  });
});
