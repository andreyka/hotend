// Settings sections for the printer on the local network and where web research comes
// from, against stand-in answers and through the shell's own commands. Secrets are write-only; trusting a certificate and agreeing to
// research are asked in the shell's own dialog, never decided by a control of the page.
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreContext, PendingContext } from "@/host/core-context";
import { PrinterLanSection, PrinterListening, ResearchLimitsNotice, ResearchSection } from "@/host/pending-sections";
import { H } from "@/host/strings";
import {
  NOT_AVAILABLE,
  type PendingCommands,
  type PrinterLanSetup,
  type ResearchCaps,
  type ResearchStatus,
  type SearchSource,
  type SearchSourceOption,
} from "@/lib/core/pending";

import { settled } from "./cable-box";
import { fakeClient } from "./fake-client";
import { standInPending } from "./fake-pending";

afterEach(cleanup);

async function show(pending: PendingCommands | null, children: React.ReactNode) {
  const view = render(
    <CoreContext value={fakeClient({})}>
      <PendingContext value={pending}>{children}</PendingContext>
    </CoreContext>,
  );
  await act(async () => {
    await settled();
  });
  return view;
}

async function click(element: HTMLElement) {
  await act(async () => {
    fireEvent.click(element);
    await settled();
  });
}

const button = (testId: string) => screen.getByTestId<HTMLButtonElement>(testId);

const CODE = "12345678";
const KEY = "tvly-not-a-real-key";

describe("Settings, Printer on your network", () => {
  const lan = (change: Partial<PrinterLanSetup> = {}): PrinterLanSetup => ({
    address: null,
    trust: "unconfirmed",
    ca_file: null,
    pin: null,
    access_code: "missing",
    access_code_store: "keychain",
    watching: false,
    access_code_present: change.access_code === "environment" || change.access_code === "secret_store",
    linked: false,
    link: null,
    ...change,
  });

  it("stops listening when asked, and says when it listens again", async () => {
    let state = lan({ address: { ip: "192.168.1.40", serial: "S1234567" }, trust: "pinned", access_code: "secret_store", linked: true, watching: true });
    const stop = vi.fn(() => {
      state = { ...state, watching: false };
      return Promise.resolve(true);
    });
    await show(standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(state)), printer_watch_stop: stop }), <PrinterLanSection />);
    expect(screen.getByTestId("printer-lan-watching").textContent).toContain(H.printerLan.stopNote);
    await click(button("printer-lan-stop"));
    expect(stop).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("printer-lan-watching")).toBeNull();
  });

  it("listens to a linked printer once when the window opens, and never to one that is not", async () => {
    for (const [setup, starts] of [
      [lan({ linked: true }), 1],
      [lan({ linked: true, watching: true }), 0],
      [lan({ linked: false }), 0],
    ] as const) {
      const start = vi.fn(() => Promise.resolve(null));
      const view = await show(
        standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(setup)), printer_watch_start: start }),
        <PrinterListening />,
      );
      view.rerender(
        <CoreContext value={fakeClient({})}>
          <PendingContext value={null}>
            <PrinterListening />
          </PendingContext>
        </CoreContext>,
      );
      expect(start).toHaveBeenCalledTimes(starts);
      cleanup();
    }
    // A shell without the printer commands: nothing happens, nothing is shown.
    const view = await show(standInPending({}), <PrinterListening />);
    expect(view.container.textContent).toBe("");
  });

  it("listens again after a mend in this card when the printer is linked and nothing listens", async () => {
    const ADDRESS = { ip: "192.168.1.40", serial: "S1234567" };
    for (const [mend, watching, starts] of [
      ["address", false, 1],
      ["code", false, 1],
      ["certificate", false, 1],
      ["address", true, 0],
      ["code", true, 0],
      ["certificate", true, 0],
    ] as const) {
      // Before the mend the supervisor stopped by itself; after it the printer is linked.
      let state = lan({ address: ADDRESS, trust: "pinned", access_code: "secret_store", link: { state: "stopped", reason: "refused twice", retry_in_s: null } });
      const linked = () => ({ ...state, linked: true, watching });
      const start = vi.fn(() => {
        state = { ...state, watching: true, link: { state: "connecting", reason: null, retry_in_s: null } };
        return Promise.resolve(null);
      });
      await show(
        standInPending({
          printer_lan_get: vi.fn(() => Promise.resolve(state)),
          printer_lan_set: vi.fn(() => {
            state = linked();
            return Promise.resolve(state);
          }),
          printer_lan_key_set: vi.fn(() => {
            state = linked();
            return Promise.resolve(null);
          }),
          printer_certificate_check: vi.fn(() => {
            state = linked();
            return Promise.resolve({ confirmed: true, setup: state });
          }),
          printer_watch_start: start,
        }),
        <PrinterLanSection />,
      );
      if (mend === "address") {
        await click(button("printer-lan-save"));
      } else if (mend === "code") {
        fireEvent.change(screen.getByTestId("printer-lan-code-field"), { target: { value: CODE } });
        await click(button("printer-lan-code-save"));
      } else {
        await click(button("printer-lan-confirm"));
      }
      expect([mend, watching, start.mock.calls.length]).toEqual([mend, watching, starts]);
      expect(screen.getByTestId("printer-lan-watching")).toBeTruthy();
      cleanup();
    }
    // A mend that leaves the printer unlinked starts nothing.
    const start = vi.fn(() => Promise.resolve(null));
    await show(
      standInPending({
        printer_lan_get: vi.fn(() => Promise.resolve(lan())),
        printer_lan_set: vi.fn(() => Promise.resolve(lan({ address: ADDRESS }))),
        printer_watch_start: start,
      }),
      <PrinterLanSection />,
    );
    fireEvent.change(screen.getByTestId("printer-lan-ip"), { target: { value: ADDRESS.ip } });
    fireEvent.change(screen.getByTestId("printer-lan-serial"), { target: { value: ADDRESS.serial } });
    await click(button("printer-lan-save"));
    expect(start).not.toHaveBeenCalled();
  });

  it("calls the shell's own printer commands through the client", async () => {
    // No stand-in: the client's commands, as the window has them.
    const keySet = vi.fn(() => Promise.resolve(null));
    const check = vi.fn(() => Promise.resolve({ confirmed: true, setup: lan({ address: { ip: "192.168.1.40", serial: "S1234567" }, trust: "pinned" }) }));
    const client = {
      printer_lan_get: vi.fn(() => Promise.resolve(lan({ address: { ip: "192.168.1.40", serial: "S1234567" } }))),
      printer_lan_key_set: keySet,
      printer_certificate_check: check,
    };
    render(
      <CoreContext value={fakeClient(client)}>
        <PendingContext value={null}>
          <PrinterLanSection />
        </PendingContext>
      </CoreContext>,
    );
    await act(async () => {
      await settled();
    });
    expect(client.printer_lan_get).toHaveBeenCalled();
    fireEvent.change(screen.getByTestId("printer-lan-code-field"), { target: { value: CODE } });
    await click(button("printer-lan-code-save"));
    expect(keySet).toHaveBeenCalledWith(CODE);
    await click(button("printer-lan-confirm"));
    // The window sends nothing with the check: the shell takes the fingerprint itself.
    expect(check).toHaveBeenCalledWith();
    expect(screen.getByTestId("printer-lan-trust").textContent).toBe(H.printerLan.trust.pinned);
  });

  it("shows its rows switched off in a window that cannot set it up", async () => {
    await show(standInPending({ printer_lan_get: vi.fn(() => Promise.reject(NOT_AVAILABLE)) }), <PrinterLanSection />);
    expect(screen.getByTestId("printer-lan").getAttribute("data-state")).toBe("unavailable");
    expect(screen.getByTestId("printer-lan-unavailable").textContent).toBe(H.printerLan.notAvailable);
    for (const id of ["printer-lan-ip", "printer-lan-serial", "printer-lan-code-field"]) {
      expect(screen.getByTestId<HTMLInputElement>(id).disabled).toBe(true);
    }
    for (const id of ["printer-lan-save", "printer-lan-code-save", "printer-lan-confirm"]) expect(button(id).disabled).toBe(true);
  });

  it("saves the address and serial", async () => {
    const set = vi.fn((ip: string, serial: string) => Promise.resolve(lan({ address: { ip, serial: serial.toUpperCase() } })));
    await show(standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(lan())), printer_lan_set: set }), <PrinterLanSection />);
    expect(screen.getByTestId("printer-lan-none").textContent).toBe(H.printerLan.notSet);
    expect(button("printer-lan-confirm").disabled).toBe(true);
    fireEvent.change(screen.getByTestId("printer-lan-ip"), { target: { value: " 192.168.1.40 " } });
    fireEvent.change(screen.getByTestId("printer-lan-serial"), { target: { value: "01p00a123456789" } });
    await click(button("printer-lan-save"));
    expect(set).toHaveBeenCalledWith("192.168.1.40", "01p00a123456789");
    expect(screen.getByTestId<HTMLInputElement>("printer-lan-serial").value).toBe("01P00A123456789");
    expect(button("printer-lan-confirm").disabled).toBe(false);
    expect(button("printer-lan-forget")).toBeTruthy();
  });

  it("sends the access code once, empties the field and shows only that a code is set", async () => {
    let source: PrinterLanSetup["access_code"] = "missing";
    const keySet = vi.fn(() => {
      source = "secret_store";
      return Promise.resolve(null);
    });
    const view = await show(
      standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(lan({ access_code: source }))), printer_lan_key_set: keySet }),
      <PrinterLanSection />,
    );
    expect(screen.getByTestId("printer-lan-code").textContent).toBe(H.printerLan.codeMissing);
    const field = screen.getByTestId<HTMLInputElement>("printer-lan-code-field");
    expect(field.type).toBe("password");
    fireEvent.change(field, { target: { value: ` ${CODE} ` } });
    await click(button("printer-lan-code-save"));
    expect(keySet).toHaveBeenCalledWith(CODE);
    expect(field.value).toBe("");
    expect(screen.getByTestId("printer-lan-code").textContent).toBe(H.printerLan.codeSet);
    expect(view.container.innerHTML).not.toContain(CODE);
    expect(button("printer-lan-code-remove")).toBeTruthy();
  });

  it("empties the access code field even when saving the code is refused", async () => {
    const keySet = vi.fn(() => Promise.reject(new Error("the key store is locked")));
    const view = await show(
      standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(lan())), printer_lan_key_set: keySet }),
      <PrinterLanSection />,
    );
    const field = screen.getByTestId<HTMLInputElement>("printer-lan-code-field");
    fireEvent.change(field, { target: { value: CODE } });
    await click(button("printer-lan-code-save"));
    expect(keySet).toHaveBeenCalledWith(CODE);
    expect(field.value).toBe("");
    expect(screen.getByTestId("printer-lan-code").textContent).toBe(H.printerLan.codeMissing);
    expect(view.container.innerHTML).not.toContain(CODE);
  });

  it("says before anything is typed that a read-only key store keeps no code, and the way out", async () => {
    const keySet = vi.fn(() => Promise.resolve(null));
    await show(
      standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(lan({ access_code_store: "environment" }))), printer_lan_key_set: keySet }),
      <PrinterLanSection />,
    );
    const field = screen.getByTestId<HTMLInputElement>("printer-lan-code-field");
    expect(field.disabled).toBe(true);
    expect(button("printer-lan-code-save").disabled).toBe(true);
    const note = screen.getByTestId("printer-lan-code-read-only").textContent;
    expect(note).toBe(H.secretStore.readOnly("BAMBU_LAN_ACCESS_CODE"));
    expect(note).toContain("HOTEND_SECRETS=file");
    expect(note).toContain("BAMBU_LAN_ACCESS_CODE=");
    expect(screen.queryByTestId("printer-lan-code-where")).toBeNull();
    // There is no form to send: nothing typed could leave the page.
    expect(field.closest("form")).toBeNull();
    expect(keySet).not.toHaveBeenCalled();
    // The address and serial are not secrets and can still be set.
    expect(screen.getByTestId<HTMLInputElement>("printer-lan-ip").disabled).toBe(false);
  });

  it("takes a code with the file store and says where it is kept", async () => {
    const keySet = vi.fn(() => Promise.resolve(null));
    await show(
      standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(lan({ access_code_store: "file" }))), printer_lan_key_set: keySet }),
      <PrinterLanSection />,
    );
    expect(screen.queryByTestId("printer-lan-code-read-only")).toBeNull();
    const field = screen.getByTestId<HTMLInputElement>("printer-lan-code-field");
    expect(field.disabled).toBe(false);
    expect(screen.getByTestId("printer-lan-code-where").textContent).toBe(`${H.printerLan.codeStoredIn.file} ${H.secretStore.fileNote}`);
    fireEvent.change(field, { target: { value: CODE } });
    await click(button("printer-lan-code-save"));
    expect(keySet).toHaveBeenCalledWith(CODE);
    expect(field.value).toBe("");
  });

  it("asks the shell's own dialog to confirm the certificate and never sends a fingerprint", async () => {
    const check = vi.fn(() => Promise.resolve({ confirmed: false, setup: lan({ address: { ip: "192.168.1.40", serial: "S1234567" } }) }));
    await show(
      standInPending({
        printer_lan_get: vi.fn(() => Promise.resolve(lan({ address: { ip: "192.168.1.40", serial: "S1234567" } }))),
        printer_certificate_check: check,
      }),
      <PrinterLanSection />,
    );
    expect(button("printer-lan-confirm").textContent).toBe("Confirm printer…");
    await click(button("printer-lan-confirm"));
    expect(check).toHaveBeenCalledWith();
    expect(screen.getByTestId("printer-lan-declined").textContent).toBe(H.printerLan.notConfirmed);
    // Nothing on the page can trust a certificate: no switch, no box to tick.
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    expect(screen.queryAllByRole("switch")).toHaveLength(0);
  });

  it("shows a confirmed certificate, and forgets it or the printer when asked", async () => {
    let state = lan({
      address: { ip: "192.168.1.40", serial: "S1234567" },
      trust: "pinned",
      pin: { ip: "192.168.1.40", serial: "S1234567", sha256: "0123456789abcdef".repeat(4), subject: "CN=S1234567", confirmed_at_ms: 1 },
    });
    const forgetPin = vi.fn(() => {
      state = { ...state, trust: "unconfirmed", pin: null };
      return Promise.resolve(null);
    });
    const clear = vi.fn(() => {
      state = { ...state, address: null };
      return Promise.resolve(null);
    });
    await show(
      standInPending({ printer_lan_get: vi.fn(() => Promise.resolve(state)), printer_certificate_forget: forgetPin, printer_lan_clear: clear }),
      <PrinterLanSection />,
    );
    expect(screen.getByTestId("printer-lan-trust").textContent).toBe(H.printerLan.trust.pinned);
    expect(screen.getByTestId("printer-lan").textContent).toContain("Fingerprint 0123456789abcdef…");
    await click(button("printer-lan-forget-certificate"));
    expect(forgetPin).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("printer-lan-trust").textContent).toBe(H.printerLan.trust.unconfirmed);
    await click(button("printer-lan-forget"));
    expect(clear).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("printer-lan-none")).toBeTruthy();
  });
});

describe("Settings, Web research", () => {
  const option = (source: SearchSource, change: Partial<SearchSourceOption> = {}): SearchSourceOption => ({
    source,
    available: true,
    reason: "",
    host: source === "keenable" ? "api.keenable.ai" : source === "tavily" ? "api.tavily.com" : "",
    needs_key: source === "tavily",
    key_present: false,
    key_from_environment: false,
    key_store: "keychain",
    keyless: source === "keenable",
    suggested: false,
    chosen: false,
    agreed: false,
    ...change,
  });

  it("calls the shell's own research commands through the client", async () => {
    // No stand-in: the client's commands, as the window has them.
    const options = [option("built_in"), option("keenable", { chosen: true }), option("tavily"), option("off")];
    const ask = vi.fn(() => Promise.resolve({ agreed: true, options: options.map((one) => (one.chosen ? { ...one, agreed: true } : one)) }));
    const keySet = vi.fn(() => Promise.resolve(null));
    const client = {
      research_source_options: vi.fn(() => Promise.resolve(options)),
      research_consent_ask: ask,
      search_key_set: keySet,
    };
    render(
      <CoreContext value={fakeClient(client)}>
        <PendingContext value={null}>
          <ResearchSection />
        </PendingContext>
      </CoreContext>,
    );
    await act(async () => {
      await settled();
    });
    expect(client.research_source_options).toHaveBeenCalled();
    await click(button("research-turn-on"));
    // The window names the source only; the shell's dialog decides.
    expect(ask).toHaveBeenCalledWith("keenable");
    expect(screen.getByTestId("research-consent-keenable").textContent).toBe(H.research.agreed);
    fireEvent.change(screen.getByTestId("research-key-keenable-field"), { target: { value: KEY } });
    await click(button("research-key-keenable-save"));
    expect(keySet).toHaveBeenCalledWith("keenable", KEY);
  });

  it("shows the choices switched off in a window that cannot change them", async () => {
    await show(standInPending({ research_source_options: vi.fn(() => Promise.reject(NOT_AVAILABLE)) }), <ResearchSection />);
    expect(screen.getByTestId("research").getAttribute("data-state")).toBe("unavailable");
    expect(screen.getByTestId("research-unavailable").textContent).toBe(H.research.notAvailable);
    const radios = screen.getAllByRole("radio");
    expect(radios).toHaveLength(4);
    for (const radio of radios) expect(radio.getAttribute("aria-disabled") ?? radio.getAttribute("data-disabled")).not.toBeNull();
    expect(button("research-turn-on").disabled).toBe(true);
    // No service is known to be chosen: no key field.
    expect(screen.queryByTestId("research-key-tavily")).toBeNull();
    expect(screen.queryByTestId("research-key-keenable")).toBeNull();
  });

  it("lists every source with where its queries go, why one cannot be chosen, and the agreement", async () => {
    const options = [
      option("built_in", { available: false, reason: "OpenAI has no built-in search in Hotend" }),
      option("keenable", { suggested: true, chosen: true }),
      option("tavily", { agreed: false }),
      option("off"),
    ];
    await show(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)) }), <ResearchSection />);
    expect(screen.getByTestId("research-source-built_in").textContent).toContain("Not available: OpenAI has no built-in search in Hotend");
    expect(screen.getByTestId("research-source-keenable").textContent).toContain("Queries go to api.keenable.ai.");
    expect(screen.getByTestId("research-source-keenable").textContent).toContain(H.research.suggested);
    expect(screen.getByTestId("research-source-keenable").textContent).toContain(H.research.keyless);
    expect(screen.getByTestId("research-consent-keenable").textContent).toBe(H.research.notAgreed);
    // Only the chosen service asks for a key, inside its own choice, and says it is optional.
    expect(screen.getByTestId("research-key-keenable-status").textContent).toBe("Key (optional)");
    expect(screen.queryByTestId("research-key-tavily")).toBeNull();
  });

  it("says that Tavily needs a key, and links only to a key page that is known", async () => {
    const open = vi.fn(() => Promise.resolve(null));
    const at = (source: SearchSource) => (
      <CoreContext value={fakeClient({ open_link: open })}>
        <PendingContext
          value={standInPending({
            research_source_options: vi.fn(() => Promise.resolve((["built_in", "keenable", "tavily", "off"] as SearchSource[]).map((one) => option(one, { chosen: one === source })))),
          })}
        >
          <ResearchSection />
        </PendingContext>
      </CoreContext>
    );
    render(at("tavily"));
    await act(async () => {
      await settled();
    });
    expect(screen.getByTestId("research-key-tavily-status").textContent).toBe(H.research.keyNeeded);
    expect(screen.queryByTestId("research-key-tavily-link")).toBeNull();
    cleanup();
    render(at("keenable"));
    await act(async () => {
      await settled();
    });
    expect(button("research-key-keenable-link").textContent).toBe("Where do I get a key?");
    await click(button("research-key-keenable-link"));
    // The window names the link; the shell holds the address.
    expect(open).toHaveBeenCalledWith("keenable_keys");
    expect(screen.queryByTestId("research-key-keenable-link-failed")).toBeNull();
    // A browser that cannot be opened is said, with the address of the shell's answer.
    open.mockRejectedValueOnce({
      kind: "internal",
      message: "the system browser could not be opened: nothing opens a link here",
      next_step: "Open https://docs.keenable.ai/api-keys in your browser.",
    });
    await click(button("research-key-keenable-link"));
    expect(screen.getByTestId("research-key-keenable-link-failed").textContent).toBe(
      "The system browser could not be opened: nothing opens a link here. Open https://docs.keenable.ai/api-keys in your browser.",
    );
    // The next click that works takes the words away.
    await click(button("research-key-keenable-link"));
    expect(screen.queryByTestId("research-key-keenable-link-failed")).toBeNull();
  });

  it("puts the button that turns research on after the key", async () => {
    await show(
      standInPending({ research_source_options: vi.fn(() => Promise.resolve([option("built_in"), option("keenable", { chosen: true }), option("tavily"), option("off")])) }),
      <ResearchSection />,
    );
    const key = screen.getByTestId("research-key-keenable-field");
    expect(key.compareDocumentPosition(button("research-turn-on")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("after a save shows the saved line with Replace and Remove, and that research still waits", async () => {
    let present = false;
    const ask = vi.fn();
    const keySet = vi.fn(() => {
      present = true;
      return Promise.resolve(null);
    });
    await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve([option("built_in"), option("keenable", { chosen: true, key_present: present }), option("tavily"), option("off")])),
        search_key_set: keySet,
        research_consent_ask: ask,
      }),
      <ResearchSection />,
    );
    expect(screen.queryByTestId("research-key-turn-on")).toBeNull();
    fireEvent.change(screen.getByTestId("research-key-keenable-field"), { target: { value: KEY } });
    expect(screen.getByTestId("research-key-keenable-unsaved").textContent).toBe("Not saved yet. Press Save to keep it.");
    await click(button("research-key-keenable-save"));
    expect(screen.queryByTestId("research-key-keenable-field")).toBeNull();
    expect(screen.getByTestId("research-key-turn-on").textContent).toBe("Key saved. Press Turn on to use Keenable.");
    // A saved key is not an agreement.
    expect(ask).not.toHaveBeenCalled();
    expect(screen.getByTestId("research-consent-keenable").textContent).toBe(H.research.notAgreed);
    expect(button("research-key-keenable-remove")).toBeTruthy();
    await click(button("research-key-keenable-replace"));
    expect(screen.getByTestId("research-key-keenable-field")).toBeTruthy();
    await click(button("research-key-keenable-cancel"));
    expect(screen.queryByTestId("research-key-keenable-field")).toBeNull();
  });

  it("says so when a typed key goes with the service it was for", async () => {
    let chosen: SearchSource = "tavily";
    const keySet = vi.fn();
    await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve((["built_in", "keenable", "tavily", "off"] as SearchSource[]).map((one) => option(one, { chosen: one === chosen })))),
        research_source_set: vi.fn((source: SearchSource) => {
          chosen = source;
          return Promise.resolve({} as never);
        }),
        search_key_set: keySet,
      }),
      <ResearchSection />,
    );
    fireEvent.change(screen.getByTestId("research-key-tavily-field"), { target: { value: KEY } });
    const keenable = screen.getAllByRole("radio").find((radio) => radio.closest("label")?.contains(screen.getByTestId("research-source-keenable")));
    await click(keenable as HTMLElement);
    expect(screen.getByTestId("research-key-dropped").textContent).toBe("The key you typed was not saved.");
    expect(keySet).not.toHaveBeenCalled();
  });

  it("turns research on only through the shell's own dialog, for the chosen source", async () => {
    const ask = vi.fn((source: SearchSource) =>
      Promise.resolve({ agreed: false, options: [option("built_in"), option("keenable", { chosen: source === "keenable" }), option("tavily"), option("off")] }),
    );
    await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve([option("built_in"), option("keenable", { chosen: true }), option("tavily"), option("off")])),
        research_consent_ask: ask,
      }),
      <ResearchSection />,
    );
    // Nothing on the page agrees by itself: no switch, no box to tick.
    const section = screen.getByTestId("research");
    expect(within(section).queryAllByRole("checkbox")).toHaveLength(0);
    expect(within(section).queryAllByRole("switch")).toHaveLength(0);
    expect(button("research-turn-on").textContent).toBe("Turn on…");
    await click(button("research-turn-on"));
    expect(ask).toHaveBeenCalledWith("keenable");
    expect(screen.getByTestId("research-declined").textContent).toBe(H.research.notAgreedNow);
  });

  it("says where the question is while the dialog is open, and no longer after it", async () => {
    const options = [option("built_in"), option("keenable", { chosen: true }), option("tavily"), option("off")];
    let close: () => void = () => undefined;
    const ask = vi.fn(
      () =>
        new Promise<never>((_resolve, reject) => {
          close = () => {
            reject({ kind: "busy", message: "a confirmation is waiting", next_step: "Answer the dialog first." });
          };
        }),
    );
    await show(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options)), research_consent_ask: ask }), <ResearchSection />);
    expect(screen.queryByTestId("research-asking")).toBeNull();
    await click(button("research-turn-on"));
    expect(screen.getByTestId("research-asking").textContent).toContain("look behind this one");
    await act(async () => {
      close();
      await settled();
    });
    expect(screen.queryByTestId("research-asking")).toBeNull();
    expect(screen.getByText("Answer the dialog first.")).toBeTruthy();
  });

  it("removes a saved key of a service that is not chosen, and leaves the choice and its agreement alone", async () => {
    let saved = true;
    const remove = vi.fn(() => {
      saved = false;
      return Promise.resolve(null);
    });
    const set = vi.fn();
    const withdraw = vi.fn();
    await show(
      standInPending({
        research_source_options: vi.fn(() =>
          Promise.resolve([option("built_in"), option("keenable", { chosen: true, agreed: true, key_present: true }), option("tavily", { key_present: saved }), option("off")]),
        ),
        research_source_set: set,
        research_consent_withdraw: withdraw,
        search_key_delete: remove,
      }),
      <ResearchSection />,
    );
    // The chosen service has its own row.
    expect(screen.queryByTestId("research-other-key-keenable")).toBeNull();
    expect(screen.getByTestId("research-other-key-tavily").textContent).toContain("A key for Tavily is saved.");
    await click(button("research-other-key-tavily-remove"));
    expect(remove).toHaveBeenCalledWith("tavily");
    expect(screen.queryByTestId("research-other-key-tavily")).toBeNull();
    expect(set).not.toHaveBeenCalled();
    expect(withdraw).not.toHaveBeenCalled();
    expect(screen.getByTestId("research-consent-keenable").textContent).toBe(H.research.agreed);
  });

  it("withdraws an agreement with one button", async () => {
    let agreed = true;
    const withdraw = vi.fn(() => {
      agreed = false;
      return Promise.resolve(null);
    });
    await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve([option("built_in", { chosen: true, agreed }), option("keenable"), option("tavily"), option("off")])),
        research_consent_withdraw: withdraw,
      }),
      <ResearchSection />,
    );
    expect(screen.getByTestId("research-consent-built_in").textContent).toBe(H.research.agreed);
    await click(button("research-turn-off"));
    expect(withdraw).toHaveBeenCalledTimes(1);
    expect(button("research-turn-on")).toBeTruthy();
  });

  it("chooses another source, which then waits for its own agreement", async () => {
    let chosen: SearchSource = "built_in";
    const set = vi.fn((source: SearchSource) => {
      chosen = source;
      return Promise.resolve({} as never);
    });
    const options = () => (["built_in", "keenable", "tavily", "off"] as SearchSource[]).map((one) => option(one, { chosen: one === chosen, agreed: one === "built_in" }));
    await show(standInPending({ research_source_options: vi.fn(() => Promise.resolve(options())), research_source_set: set }), <ResearchSection />);
    const tavily = screen.getAllByRole("radio").find((radio) => radio.closest("label")?.contains(screen.getByTestId("research-source-tavily")));
    await click(tavily as HTMLElement);
    expect(set).toHaveBeenCalledWith("tavily");
    expect(screen.getByTestId("research-consent-tavily").textContent).toBe(H.research.notAgreed);
    expect(button("research-turn-on").disabled).toBe(false);
  });

  it("sends a search key once and empties the field", async () => {
    let present = false;
    const keySet = vi.fn(() => {
      present = true;
      return Promise.resolve(null);
    });
    const view = await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve([option("built_in"), option("keenable"), option("tavily", { chosen: true, key_present: present }), option("off")])),
        search_key_set: keySet,
      }),
      <ResearchSection />,
    );
    const field = screen.getByTestId<HTMLInputElement>("research-key-tavily-field");
    expect(field.type).toBe("password");
    fireEvent.change(field, { target: { value: KEY } });
    await click(button("research-key-tavily-save"));
    expect(keySet).toHaveBeenCalledWith("tavily", KEY);
    expect(field.value).toBe("");
    expect(screen.getByTestId("research-key-tavily-status").textContent).toBe(H.research.keySaved);
    expect(view.container.innerHTML).not.toContain(KEY);
  });

  it("says before anything is typed that a read-only key store keeps no key, and the way out", async () => {
    const keySet = vi.fn(() => Promise.resolve(null));
    const all = (change: Partial<SearchSourceOption>) =>
      (["built_in", "keenable", "tavily", "off"] as SearchSource[]).map((one) => option(one, change));
    for (const [service, variable] of [
      ["keenable", "KEENABLE_API_KEY"],
      ["tavily", "TAVILY_API_KEY"],
    ] as const) {
      cleanup();
      await show(
        standInPending({
          research_source_options: vi.fn(() => Promise.resolve(all({ key_store: "environment" }).map((one) => ({ ...one, chosen: one.source === service })))),
          search_key_set: keySet,
        }),
        <ResearchSection />,
      );
      expect(screen.getByTestId<HTMLInputElement>(`research-key-${service}-field`).disabled).toBe(true);
      expect(button(`research-key-${service}-save`).disabled).toBe(true);
      const note = screen.getByTestId(`research-key-${service}-read-only`).textContent;
      expect(note).toBe(H.secretStore.readOnly(variable));
      expect(note).toContain("HOTEND_SECRETS=file");
      expect(screen.queryByTestId(`research-key-${service}-where`)).toBeNull();
    }
    expect(keySet).not.toHaveBeenCalled();
    // Choosing a source is not a secret and stays possible.
    expect(button("research-turn-on").disabled).toBe(false);
  });

  it("takes a key with the file store, says where it is kept, and names a key from the environment", async () => {
    let present = false;
    const keySet = vi.fn(() => {
      present = true;
      return Promise.resolve(null);
    });
    await show(
      standInPending({
        research_source_options: vi.fn(() =>
          Promise.resolve([
            option("built_in", { key_store: "file" }),
            option("keenable", { key_store: "file" }),
            option("tavily", { chosen: true, key_store: "file", key_present: present }),
            option("off", { key_store: "file" }),
          ]),
        ),
        search_key_set: keySet,
      }),
      <ResearchSection />,
    );
    expect(screen.queryByTestId("research-key-tavily-read-only")).toBeNull();
    expect(screen.getByTestId("research-key-tavily-where").textContent).toBe(`${H.research.keyStoredIn.file} ${H.secretStore.fileNote}`);
    const field = screen.getByTestId<HTMLInputElement>("research-key-tavily-field");
    expect(field.disabled).toBe(false);
    fireEvent.change(field, { target: { value: KEY } });
    await click(button("research-key-tavily-save"));
    expect(keySet).toHaveBeenCalledWith("tavily", KEY);
    expect(field.value).toBe("");
    expect(screen.getByTestId("research-key-tavily-status").textContent).toBe(H.research.keySavedIn.file);
    expect(button("research-key-tavily-remove")).toBeTruthy();

    // A key in the environment is used instead of a saved one: no field, nothing to remove.
    cleanup();
    await show(
      standInPending({
        research_source_options: vi.fn(() =>
          Promise.resolve([option("built_in"), option("keenable", { chosen: true, key_store: "file", key_present: true, key_from_environment: true }), option("tavily"), option("off")]),
        ),
      }),
      <ResearchSection />,
    );
    expect(screen.getByTestId("research-key-keenable-status").textContent).toBe(H.secretStore.fromEnvironment("KEENABLE_API_KEY"));
    for (const part of ["remove", "replace", "field"]) expect(screen.queryByTestId(`research-key-keenable-${part}`)).toBeNull();
  });

  it("empties the key field even when saving the key is refused", async () => {
    const keySet = vi.fn(() => Promise.reject(new Error("the key store is locked")));
    const view = await show(
      standInPending({
        research_source_options: vi.fn(() => Promise.resolve([option("built_in"), option("keenable"), option("tavily", { chosen: true }), option("off")])),
        search_key_set: keySet,
      }),
      <ResearchSection />,
    );
    const field = screen.getByTestId<HTMLInputElement>("research-key-tavily-field");
    fireEvent.change(field, { target: { value: KEY } });
    await click(button("research-key-tavily-save"));
    expect(keySet).toHaveBeenCalledWith("tavily", KEY);
    expect(field.value).toBe("");
    expect(view.container.innerHTML).not.toContain(KEY);
  });
});

describe("Settings, Web research limits", () => {
  const PROJECT_ID = "p-grinder";
  // The core's sentence for the chosen source, as the status carries it: the window has no copy.
  const COST =
    "Each search and page read counts against Keenable's free trial of 1,000 requests an hour, shared by everyone on this internet address, and stays in the project's conversation, where it is read again with every later message.";
  const ROOM_COST = "A full room of 1024 kB is about 262k tokens sent with each message.";
  const status = (change: Partial<ResearchStatus> = {}): ResearchStatus => ({
    state: "on",
    message: "Web research is on.",
    search: true,
    fetch: true,
    searches_used: 7,
    searches_cap: 20,
    fetches_used: 2,
    fetches_cap: 12,
    searches_per_turn: 10,
    fetches_per_turn: 6,
    billed_searches: 7,
    search_fee_micro_usd: 70000,
    result_bytes: 300 * 1024,
    result_bytes_cap: 768 * 1024,
    result_tokens_estimate: 76800,
    acknowledged: true,
    project: {
      enabled: true,
      allowed_domains: [],
      blocked_domains: [],
      follow_links: false,
      allow_pdf: false,
      searches_per_project: null,
      fetches_per_project: null,
    },
    source: "keenable",
    service_host: "api.keenable.ai",
    key_present: false,
    keyless: true,
    raised_cap_cost: COST,
    room_cost: ROOM_COST,
    cap_defaults: { searches_per_message: 10, fetches_per_message: 6, searches_per_project: 20, fetches_per_project: 12, room_kb: 768 },
    cap_ceilings: { searches_per_message: 10, fetches_per_message: 10, searches_per_project: 200, fetches_per_project: 200, room_kb: 4096 },
    ...change,
  });
  const NO_CAPS: ResearchCaps = { searches_per_message: null, fetches_per_message: null, searches_per_project: null, fetches_per_project: null, room_kb: null };
  const option = (source: SearchSource, change: Partial<SearchSourceOption> = {}): SearchSourceOption => ({
    source,
    available: true,
    reason: "",
    host: source === "keenable" ? "api.keenable.ai" : "",
    needs_key: source === "tavily",
    key_present: false,
    key_from_environment: false,
    key_store: "keychain",
    keyless: source === "keenable",
    suggested: false,
    chosen: false,
    agreed: false,
    ...change,
  });
  const options = () => Promise.resolve([option("built_in"), option("keenable", { chosen: true, agreed: true }), option("tavily"), option("off")]);
  const capField = (name: string) => screen.getByRole<HTMLInputElement>("textbox", { name });

  async function commit(input: HTMLInputElement, typed: string) {
    await act(async () => {
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value: typed } });
      fireEvent.blur(input);
      await settled();
    });
  }

  it("shows what the open project used and has left of each cap, and the kB kept", async () => {
    await show(
      standInPending({ research_source_options: vi.fn(options), research_status: vi.fn(() => Promise.resolve(status())) }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    const limits = screen.getByTestId("research-limits");
    expect(limits.textContent).toContain("7 used, 13 left of 20.");
    expect(limits.textContent).toContain("2 used, 10 left of 12.");
    // The room for kept web results: what is kept, that a full room ends research before
    // the counts do, and that it is raised here.
    expect(limits.textContent).toContain(H.research.storedUsed(300, 768));
    expect(H.research.storedUsed(300, 768)).toContain("even with searches left");
    expect(capField(H.research.caps.room_kb).value).toBe("768");
    expect(screen.getByTestId("research-cap-room_kb-room").textContent).toBe("Up to 4096.");
    expect(capField(H.research.caps.searches_per_message).value).toBe("10");
    expect(capField(H.research.caps.fetches_per_message).value).toBe("6");
    // Searches per message is at its ceiling: it can only be lowered.
    expect(screen.getByTestId("research-cap-searches_per_message-room").textContent).toBe(
      "Already at its ceiling of 10: it can only be lowered.",
    );
    expect(screen.getByTestId("research-cap-fetches_per_message-room").textContent).toBe("Up to 10.");
    // Every cap at its default: no cost line.
    expect(screen.queryByText(COST)).toBeNull();
    expect(screen.queryByText(ROOM_COST)).toBeNull();
  });

  it("raises the room for kept web results through the same dialog, with its own cost", async () => {
    const set = vi.fn(() => Promise.resolve({ changed: true, status: status({ result_bytes_cap: 1024 * 1024 }) }));
    await show(
      standInPending({ research_source_options: vi.fn(options), research_status: vi.fn(() => Promise.resolve(status())), research_caps_set: set }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    await commit(capField(H.research.caps.room_kb), "1024");
    expect(set).toHaveBeenCalledWith(PROJECT_ID, { ...NO_CAPS, room_kb: 1024 });
    expect(capField(H.research.caps.room_kb).value).toBe("1024");
    expect(screen.getByTestId("research-cap-room_kb-cost").textContent).toBe(ROOM_COST);
    expect(screen.queryByTestId("research-cap-searches_per_project-cost")).toBeNull();
    expect(screen.queryByText(COST)).toBeNull();
  });

  it("lowers a cap at once and leaves a raise to the shell's dialog", async () => {
    const set = vi.fn((_project: string, caps: ResearchCaps) =>
      Promise.resolve(
        caps.searches_per_project === 5
          ? { changed: true, status: status({ searches_cap: 5, project: { ...status().project, searches_per_project: 5 } }) }
          : { changed: false, status: status({ searches_cap: 5 }) },
      ),
    );
    await show(
      standInPending({ research_source_options: vi.fn(options), research_status: vi.fn(() => Promise.resolve(status())), research_caps_set: set }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    await commit(capField(H.research.caps.searches_per_project), "5");
    // Only the cap and the project: never a confirmation.
    expect(set).toHaveBeenLastCalledWith(PROJECT_ID, { ...NO_CAPS, searches_per_project: 5 });
    expect(screen.getByTestId("research-limits").textContent).toContain("7 used, 0 left of 5.");
    expect(screen.queryByTestId("research-not-raised")).toBeNull();

    // A raise the person cancels in the dialog: the cap stays and the window says so.
    await commit(capField(H.research.caps.searches_per_project), "40");
    expect(set).toHaveBeenLastCalledWith(PROJECT_ID, { ...NO_CAPS, searches_per_project: 40 });
    expect(screen.getByTestId("research-not-raised").textContent).toBe(H.research.notRaised);
    expect(capField(H.research.caps.searches_per_project).value).toBe("5");
  });

  it("shows the cost line next to a cap raised above its default", async () => {
    const set = vi.fn(() => Promise.resolve({ changed: true, status: status({ fetches_per_turn: 9 }) }));
    await show(
      standInPending({ research_source_options: vi.fn(options), research_status: vi.fn(() => Promise.resolve(status({ searches_cap: 40 }))), research_caps_set: set }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    expect(screen.getByTestId("research-cap-searches_per_project-cost").textContent).toBe(COST);
    expect(screen.queryByTestId("research-cap-fetches_per_message-cost")).toBeNull();
    await commit(capField(H.research.caps.fetches_per_message), "9");
    expect(set).toHaveBeenCalledWith(PROJECT_ID, { ...NO_CAPS, fetches_per_message: 9 });
    expect(screen.getByTestId("research-cap-fetches_per_message-cost").textContent).toBe(COST);
    expect(screen.queryByTestId("research-cap-searches_per_project-cost")).toBeNull();
  });

  it("takes the defaults, the ceilings and the cost from the core's status", async () => {
    const own = "Each search costs you about $0.03 in search fees at your AI provider.";
    await show(
      standInPending({
        research_source_options: vi.fn(options),
        research_status: vi.fn(() =>
          Promise.resolve(
            status({
              searches_cap: 25,
              fetches_per_turn: 4,
              raised_cap_cost: own,
              cap_defaults: { searches_per_message: 10, fetches_per_message: 6, searches_per_project: 30, fetches_per_project: 12, room_kb: 768 },
              cap_ceilings: { searches_per_message: 8, fetches_per_message: 4, searches_per_project: 50, fetches_per_project: 50, room_kb: 4096 },
            }),
          ),
        ),
      }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    // 25 is under this default of 30: no cost line.
    expect(screen.queryByTestId("research-cap-searches_per_project-cost")).toBeNull();
    expect(screen.getByTestId("research-cap-searches_per_project-room").textContent).toBe("Up to 50.");
    expect(screen.getByTestId("research-cap-fetches_per_message-room").textContent).toBe(
      "Already at its ceiling of 4: it can only be lowered.",
    );
    expect(screen.getByTestId("research-cap-searches_per_message-room").textContent).toBe(
      "Already at its ceiling of 8: it can only be lowered.",
    );
    expect(screen.queryByText(own)).toBeNull();
    cleanup();
    await show(
      standInPending({
        research_source_options: vi.fn(options),
        research_status: vi.fn(() => Promise.resolve(status({ searches_cap: 40, raised_cap_cost: own }))),
      }),
      <ResearchSection projectId={PROJECT_ID} />,
    );
    expect(screen.getByTestId("research-cap-searches_per_project-cost").textContent).toBe(own);
  });

  it("asks for a project when Settings was not opened from one", async () => {
    const research = vi.fn(() => Promise.resolve(status()));
    await show(standInPending({ research_source_options: vi.fn(options), research_status: research }), <ResearchSection />);
    expect(screen.getByTestId("research-limits-card").textContent).toBe(H.research.limitsNoProject);
    expect(research).not.toHaveBeenCalled();
  });

  it("tells once which limits moved to the new defaults, until dismissed", async () => {
    const line =
      "Web research limits changed to the new defaults: searches per message from 3 to 10. You can change them in Settings, AI model, Web research.";
    const notice = vi.fn(() => Promise.resolve(line));
    await show(standInPending({ research_limits_notice: notice }), <ResearchLimitsNotice />);
    expect(notice).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("research-limits-notice").textContent).toContain(line);
    await click(button("research-limits-notice-dismiss"));
    expect(screen.queryByTestId("research-limits-notice")).toBeNull();
  });

  it("shows nothing when no limit moved, or the shell does not carry the notice", async () => {
    await show(standInPending({ research_limits_notice: vi.fn(() => Promise.resolve(null)) }), <ResearchLimitsNotice />);
    expect(screen.queryByTestId("research-limits-notice")).toBeNull();
    cleanup();
    await show(standInPending({ research_limits_notice: vi.fn(() => Promise.reject(NOT_AVAILABLE)) }), <ResearchLimitsNotice />);
    expect(screen.queryByTestId("research-limits-notice")).toBeNull();
  });
});

