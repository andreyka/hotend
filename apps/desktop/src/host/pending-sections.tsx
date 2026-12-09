// Settings sections whose commands come through @/lib/core/pending: the printer on the
// local network (Settings, Printer) and where web research comes from (Settings, AI model).
// In a window whose shell does not carry them they show their rows switched off and say so. What only a person may decide, trusting the printer's certificate and agreeing
// to send searches somewhere, is asked in the shell's own native dialog: the window has a
// button that asks for that dialog, and never a switch that decides it.
import { ExternalLink } from "lucide-react";
import { Fragment, useCallback, useEffect, useRef, useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NumberField } from "@/components/ui/number-field";
import { RadioGroup, RadioRow } from "@/components/ui/radio-group";
import { toApiError, type ApiError, type LinkId } from "@/lib/core";
import {
  isNotAvailable,
  type PrinterLanSetup,
  type CapNumbers,
  type ResearchCaps,
  type ResearchStatus,
  type SearchService,
  type SearchSource,
  type SearchSourceOption,
} from "@/lib/core/pending";
import { cn } from "@/lib/utils";
import { ApiErrorCard, OutsideLink, StatusIcon } from "@/hotend/bits";

import { useCore, usePending } from "./core-context";
import { Row } from "./sections";
import { H } from "./strings";

const CARD = "rounded-card border border-app-line bg-app-raised p-4";

function Sub({ children }: { children: string }) {
  return <h2 className="t-label pt-6 pb-2 text-app-text-2">{children}</h2>;
}

function NotAvailable({ text, testId }: { text: string; testId: string }) {
  return (
    <p className="t-ui flex gap-2 text-app-text-2" data-testid={testId}>
      <StatusIcon kind="note" className="mt-px" />
      <span className="min-w-0 flex-1">{text}</span>
    </p>
  );
}

type Loaded<T> = { state: "loading" } | { state: "unavailable" } | { state: "ready"; value: T } | { state: "failed"; error: ApiError };

/** A pending command's answer, or that the shell does not carry it yet, or its error. */
async function loadedFrom<T>(answer: Promise<T>): Promise<Loaded<T>> {
  try {
    return { state: "ready", value: await answer };
  } catch (thrown) {
    return isNotAvailable(thrown) ? { state: "unavailable" } : { state: "failed", error: toApiError(thrown) };
  }
}

/** Runs one command at a time and keeps its error. */
function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const run = useCallback(async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (thrown) {
      setError(toApiError(thrown));
    } finally {
      setBusy(false);
    }
  }, []);
  return { busy, error, run };
}

/**
 * A write-only secret: the field sends what is typed and is emptied the moment it is sent,
 * whether the save then succeeds or is refused (the refusal is shown, and the secret is
 * typed again). Nothing that was typed or stored stays in the page.
 *
 * When the key store keeps nothing (`HOTEND_SECRETS=env`), `readOnly` is the reason and
 * the way out: it is shown above the field, which is switched off, before anything is typed.
 *
 * Text that was typed and not saved is said under the field, and told to `onDraft`.
 */
function SecretField({
  label,
  placeholder,
  saveLabel,
  disabled,
  readOnly = null,
  testId,
  onSave,
  onDraft,
}: {
  label: string;
  placeholder: string;
  saveLabel: string;
  disabled: boolean;
  readOnly?: string | null;
  testId: string;
  onSave(secret: string): Promise<boolean>;
  /** Told whether the field holds text that is not saved; false when the field goes. */
  onDraft?: (unsaved: boolean) => void;
}) {
  const [secret, setSecret] = useState("");
  const [saving, setSaving] = useState(false);
  const unsaved = secret.trim() !== "";
  useEffect(() => {
    if (!unsaved) return;
    onDraft?.(true);
    return () => onDraft?.(false);
  }, [unsaved, onDraft]);
  if (readOnly !== null) {
    return (
      <div className="space-y-1.5">
        <NotAvailable text={readOnly} testId={`${testId}-read-only`} />
        <div className="flex items-center gap-2">
          <Input type="password" value="" disabled readOnly aria-label={label} placeholder={placeholder} data-testid={`${testId}-field`} />
          <Button type="button" variant="outline" disabled data-testid={`${testId}-save`}>
            {saveLabel}
          </Button>
        </div>
      </div>
    );
  }
  return (
    <div className="space-y-1.5">
      <form
        className="flex items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          const text = secret.trim();
          if (text === "" || saving || disabled) return;
          setSaving(true);
          setSecret("");
          void onSave(text)
            .catch(() => false)
            .finally(() => {
              setSaving(false);
            });
        }}
      >
        <Input
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={secret}
          disabled={disabled}
          readOnly={saving}
          aria-label={label}
          placeholder={placeholder}
          data-testid={`${testId}-field`}
          onChange={(event) => {
            setSecret(event.target.value);
          }}
        />
        <Button type="submit" variant="outline" disabled={disabled || saving || secret.trim() === ""} data-testid={`${testId}-save`}>
          {saveLabel}
        </Button>
      </form>
      {unsaved ? (
        <p className="t-caption text-app-text-2" data-testid={`${testId}-unsaved`}>
          {H.secretStore.unsaved(saveLabel)}
        </p>
      ) : null}
    </div>
  );
}

// ---- the printer on the local network ---------------------------------------------------

function accessCodeText(source: PrinterLanSetup["access_code"]): string {
  switch (source) {
    case "environment":
      return H.printerLan.codeEnv;
    case "secret_store":
      return H.printerLan.codeSet;
    case "missing":
      return H.printerLan.codeMissing;
    case "unreadable":
      return H.printerLan.codeUnreadable;
  }
}

/** Settings, Printer: the printer whose status Hotend reads on the local network. */
export function PrinterLanSection() {
  return (
    <>
      <Sub>{H.printerLan.title}</Sub>
      <div className={CARD}>
        <PrinterLanFields />
      </div>
    </>
  );
}

/**
 * The fields of the printer on the local network, without a card of their own.
 *
 * `firstStart` is for the first-start page: the fields are optional there, and what undoes
 * something (removing the code, forgetting the certificate or the printer, no longer
 * listening) is left to Settings.
 */
export function PrinterLanFields({
  firstStart = false,
  onUnsaved,
}: {
  firstStart?: boolean;
  /** Told whether an address, a serial or a code was typed and is not saved. */
  onUnsaved?: (unsaved: boolean) => void;
}) {
  const pending = usePending();
  const [loaded, setLoaded] = useState<Loaded<PrinterLanSetup>>({ state: "loading" });
  const [ip, setIp] = useState("");
  const [serial, setSerial] = useState("");
  const [codeDraft, setCodeDraft] = useState(false);
  const [declined, setDeclined] = useState(false);
  const { busy, error, run } = useAction();

  const apply = useCallback((next: Loaded<PrinterLanSetup>) => {
    setLoaded(next);
    if (next.state !== "ready") return;
    setIp(next.value.address?.ip ?? "");
    setSerial(next.value.address?.serial ?? "");
  }, []);
  const show = (setup: PrinterLanSetup) => {
    apply({ state: "ready", value: setup });
  };
  const fetchSetup = useCallback(() => loadedFrom(pending.printer_lan_get()), [pending]);
  const read = async () => {
    apply(await fetchSetup());
  };
  // After a mend in this card (address and serial, access code, certificate): a linked
  // printer that nothing listens to is listened to again, without a window restart. The
  // supervisor stops by itself on a refused code, a certificate or a setup it cannot use.
  const listenIfLinked = async (setup: PrinterLanSetup) => {
    show(setup);
    if (!setup.linked || setup.watching) return;
    await pending.printer_watch_start();
    show(await pending.printer_lan_get());
  };

  useEffect(() => {
    let gone = false;
    void fetchSetup().then((next) => {
      if (!gone) apply(next);
    });
    return () => {
      gone = true;
    };
  }, [fetchSetup, apply]);

  const unavailable = loaded.state !== "ready";
  const setup = loaded.state === "ready" ? loaded.value : null;
  const off = unavailable || busy;
  // Where a typed code would be kept; with the environment store, nowhere.
  const codeStore = setup?.access_code_store ?? null;
  const codeReadOnly = codeStore === "environment" ? H.secretStore.readOnly(H.printerLan.codeVariable) : null;
  const unsaved = codeDraft || (setup !== null && (ip.trim() !== (setup.address?.ip ?? "") || serial.trim() !== (setup.address?.serial ?? "")));
  useEffect(() => {
    if (!unsaved) return;
    onUnsaved?.(true);
    return () => onUnsaved?.(false);
  }, [unsaved, onUnsaved]);

  return (
    <div className="space-y-3" data-testid="printer-lan" data-state={loaded.state}>
      {firstStart ? (
        <div className="space-y-1">
          <p className="t-ui-strong">{H.printerLan.optional}</p>
          <p className="t-ui max-w-[68ch] text-app-text-2" data-testid="printer-lan-later">
            {setup?.linked ? H.printerLan.readsOnly : `${H.printerLan.notNow} ${H.printerLan.readsOnly}`}
          </p>
        </div>
      ) : (
        <p className="t-ui max-w-[68ch] text-app-text-2">{H.printerLan.why}</p>
      )}
      {loaded.state === "unavailable" ? <NotAvailable text={H.printerLan.notAvailable} testId="printer-lan-unavailable" /> : null}
      {loaded.state === "failed" ? <ApiErrorCard error={loaded.error} /> : null}

      <form
        className="space-y-2"
        onSubmit={(event) => {
          event.preventDefault();
          void run(async () => {
            await listenIfLinked(await pending.printer_lan_set(ip.trim(), serial.trim()));
          });
        }}
      >
        <Row label={H.printerLan.ip}>
          <Input
            value={ip}
            disabled={off}
            aria-label={H.printerLan.ip}
            placeholder={H.printerLan.ipPlaceholder}
            inputMode="decimal"
            spellCheck={false}
            data-testid="printer-lan-ip"
            onChange={(event) => {
              setIp(event.target.value);
            }}
          />
        </Row>
        <Row label={H.printerLan.serial}>
          <Input
            value={serial}
            disabled={off}
            aria-label={H.printerLan.serial}
            placeholder={H.printerLan.serialPlaceholder}
            spellCheck={false}
            data-testid="printer-lan-serial"
            onChange={(event) => {
              setSerial(event.target.value);
            }}
          />
        </Row>
        <Row label="">
          <Button type="submit" variant="outline" size="sm" disabled={off || ip.trim() === "" || serial.trim() === ""} data-testid="printer-lan-save">
            {busy ? H.printerLan.saving : H.printerLan.save}
          </Button>
        </Row>
      </form>

      <Row label={H.printerLan.accessCode} top>
        <div className="space-y-1.5">
          <p className="t-ui min-h-7 py-[5px]" data-testid="printer-lan-code">
            {setup ? accessCodeText(setup.access_code) : H.printerLan.codeMissing}
          </p>
          <SecretField
            label={H.printerLan.accessCode}
            placeholder={H.printerLan.codePlaceholder}
            saveLabel={H.printerLan.codeSave}
            disabled={off}
            readOnly={codeReadOnly}
            testId="printer-lan-code"
            onDraft={setCodeDraft}
            onSave={async (code) => {
              let stored = false;
              await run(async () => {
                await pending.printer_lan_key_set(code);
                stored = true;
                await listenIfLinked(await pending.printer_lan_get());
              });
              return stored;
            }}
          />
          {codeReadOnly === null ? (
            <p className="t-caption text-app-text-2" data-testid="printer-lan-code-where">
              {codeStore ? H.printerLan.codeStoredIn[codeStore] : H.printerLan.codeStored}
              {codeStore === "file" ? ` ${H.secretStore.fileNote}` : ""}
            </p>
          ) : null}
          {setup?.access_code === "secret_store" && !firstStart ? (
            <Button
              variant="ghost"
              size="sm"
              className="-ml-2"
              disabled={off}
              data-testid="printer-lan-code-remove"
              onClick={() => {
                void run(async () => {
                  await pending.printer_lan_key_delete();
                  await read();
                });
              }}
            >
              {H.printerLan.codeRemove}
            </Button>
          ) : null}
        </div>
      </Row>

      <Row label={H.printerLan.certificate} top>
        <div className="space-y-1.5">
          <p className="t-ui min-h-7 py-[5px]" data-testid="printer-lan-trust">
            {setup ? (H.printerLan.trust[setup.trust] ?? setup.trust) : H.printerLan.trust.unconfirmed}
          </p>
          {setup?.pin ? <p className="t-mono text-app-text-2">{H.printerLan.pinned(setup.pin.sha256)}</p> : null}
          <div className="flex flex-wrap gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={off || setup?.address == null || setup.trust === "ca_file"}
              data-testid="printer-lan-confirm"
              onClick={() => {
                setDeclined(false);
                void run(async () => {
                  const answer = await pending.printer_certificate_check();
                  show(answer.setup);
                  setDeclined(!answer.confirmed);
                  if (answer.confirmed) await listenIfLinked(answer.setup);
                });
              }}
            >
              {H.printerLan.confirm}
            </Button>
            {setup?.pin && !firstStart ? (
              <Button
                variant="ghost"
                size="sm"
                disabled={off}
                data-testid="printer-lan-forget-certificate"
                onClick={() => {
                  void run(async () => {
                    await pending.printer_certificate_forget();
                    await read();
                  });
                }}
              >
                {H.printerLan.forgetCertificate}
              </Button>
            ) : null}
          </div>
          <p className="t-caption max-w-[60ch] text-app-text-2">{H.printerLan.confirmNote}</p>
          {declined ? (
            <p className="t-ui text-app-text-2" role="status" data-testid="printer-lan-declined">
              {H.printerLan.notConfirmed}
            </p>
          ) : null}
        </div>
      </Row>

      {setup?.watching ? (
        <div className="space-y-1" data-testid="printer-lan-watching">
          <p className="t-ui text-app-text-2">{H.printerLan.watching}</p>
          {firstStart ? null : (
            <>
              <Button
                variant="outline"
                size="sm"
                disabled={off}
                data-testid="printer-lan-stop"
                onClick={() => {
                  void run(async () => {
                    await pending.printer_watch_stop();
                    await read();
                  });
                }}
              >
                {H.printerLan.stopListening}
              </Button>
              <p className="t-caption text-app-text-2">{H.printerLan.stopNote}</p>
            </>
          )}
        </div>
      ) : null}
      {firstStart ? null : setup?.address ? (
        <div className="space-y-1 border-t border-app-line pt-3">
          <Button
            variant="outline"
            size="sm"
            disabled={off}
            data-testid="printer-lan-forget"
            onClick={() => {
              void run(async () => {
                await pending.printer_lan_clear();
                await read();
              });
            }}
          >
            {H.printerLan.forget}
          </Button>
          <p className="t-caption text-app-text-2">{H.printerLan.forgetNote}</p>
        </div>
      ) : loaded.state === "ready" ? (
        <p className="t-ui text-app-text-2" data-testid="printer-lan-none">
          {H.printerLan.notSet}
        </p>
      ) : null}
      {error ? <ApiErrorCard error={error} /> : null}
    </div>
  );
}

// ---- where web research comes from ------------------------------------------------------

const SOURCES: SearchSource[] = ["built_in", "keenable", "tavily", "off"];
const SERVICES: Record<SearchService, { label: string; variable: string; link: LinkId | null }> = {
  keenable: { label: "Keenable", variable: "KEENABLE_API_KEY", link: "keenable_keys" },
  // No address is known for Tavily's keys: no link.
  tavily: { label: "Tavily", variable: "TAVILY_API_KEY", link: null },
};

/** The search service a source is, if it is one. */
function serviceOf(source: SearchSource | undefined): SearchService | null {
  return source === "keenable" || source === "tavily" ? source : null;
}

/**
 * The chosen search service's key, as the AI key's row: a write-only field with a link to
 * where a key comes from, or the saved line with Replace and Remove and no field.
 */
function ServiceKey({
  service,
  option,
  disabled,
  onChanged,
  onDraft,
  run,
}: {
  service: SearchService;
  option: SearchSourceOption;
  disabled: boolean;
  onChanged(): Promise<void>;
  onDraft(unsaved: boolean): void;
  run(work: () => Promise<void>): Promise<void>;
}) {
  const pending = usePending();
  const client = useCore();
  const [replacing, setReplacing] = useState(false);
  const { label, variable, link } = SERVICES[service];
  const present = option.key_present;
  const fromEnvironment = present && option.key_from_environment;
  const store = option.key_store;
  // With the environment store nothing typed here could be kept: said before typing.
  const readOnly = store === "environment" ? H.secretStore.readOnly(variable) : null;
  const changeable = present && !fromEnvironment && readOnly === null;
  return (
    <div
      className="mb-2 ml-8 space-y-1.5"
      data-testid={`research-key-${service}`}
      // The arrow keys move in the field, not between the choices around it.
      onKeyDown={(event) => {
        event.stopPropagation();
      }}
    >
      <div className="flex flex-wrap items-center gap-2">
        <p className="t-ui flex min-h-7 flex-1 items-center gap-2" data-testid={`research-key-${service}-status`}>
          {present ? <StatusIcon kind="ok" /> : null}
          {fromEnvironment
            ? H.secretStore.fromEnvironment(variable)
            : present
              ? (H.research.keySavedIn[store] ?? H.research.keySaved)
              : option.needs_key
                ? H.research.keyNeeded
                : H.research.keyOptional}
        </p>
        {changeable && !replacing ? (
          <>
            <Button
              variant="outline"
              size="sm"
              disabled={disabled}
              data-testid={`research-key-${service}-replace`}
              onClick={() => {
                setReplacing(true);
              }}
            >
              {H.research.keyReplace}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={disabled}
              data-testid={`research-key-${service}-remove`}
              onClick={() => {
                void run(async () => {
                  await pending.search_key_delete(service);
                  await onChanged();
                });
              }}
            >
              {H.research.keyRemove}
            </Button>
          </>
        ) : null}
        {changeable && replacing ? (
          <Button
            variant="ghost"
            size="sm"
            data-testid={`research-key-${service}-cancel`}
            onClick={() => {
              setReplacing(false);
            }}
          >
            {H.research.keyCancel}
          </Button>
        ) : null}
      </div>
      {!present || (changeable && replacing) ? (
        <>
          <SecretField
            label={H.research.key(label)}
            placeholder={H.research.keyPlaceholder}
            saveLabel={H.research.keySave}
            disabled={disabled}
            readOnly={readOnly}
            testId={`research-key-${service}`}
            onDraft={onDraft}
            onSave={async (key) => {
              let stored = false;
              await run(async () => {
                await pending.search_key_set(service, key);
                stored = true;
                setReplacing(false);
                await onChanged();
              });
              return stored;
            }}
          />
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
            {readOnly === null ? (
              <p className="t-caption text-app-text-2" data-testid={`research-key-${service}-where`}>
                {H.research.keyStoredIn[store] ?? H.research.keyStored}
                {store === "file" ? ` ${H.secretStore.fileNote}` : ""}
              </p>
            ) : null}
            {link ? (
              <OutsideLink
                variant="link"
                size="sm"
                className="h-auto p-0 text-app-accent"
                testId={`research-key-${service}-link`}
                open={() => client.open_link(link)}
              >
                {H.research.whereKey}
                <ExternalLink className="size-3.5" strokeWidth={1.5} aria-hidden />
              </OutsideLink>
            ) : null}
          </div>
        </>
      ) : null}
    </div>
  );
}

// The four web research caps. Their defaults, ceilings and the cost of a raised one come
// with the core's status; only the core decides.
type CapName = keyof CapNumbers;
const NO_CAPS: ResearchCaps = {
  searches_per_message: null,
  fetches_per_message: null,
  searches_per_project: null,
  fetches_per_project: null,
  room_kb: null,
};

function capsOf(status: ResearchStatus): Record<CapName, number> {
  return {
    searches_per_message: status.searches_per_turn,
    fetches_per_message: status.fetches_per_turn,
    searches_per_project: status.searches_cap,
    fetches_per_project: status.fetches_cap,
    room_kb: Math.round(status.result_bytes_cap / 1024),
  };
}

/**
 * The open project's web research limits: what it used and has left, and the caps. Lowering
 * a cap applies at once; raising one asks in the shell's own native dialog, which shows what
 * it costs, and the cap moves only when the person confirms there.
 */
function ResearchLimits({ projectId }: { projectId: string }) {
  const pending = usePending();
  const [loaded, setLoaded] = useState<Loaded<ResearchStatus>>({ state: "loading" });
  const [notRaised, setNotRaised] = useState(false);
  // Counts answers, so that a field the dialog did not change shows the cap again.
  const [answers, setAnswers] = useState(0);
  const { busy, error, run } = useAction();

  useEffect(() => {
    let gone = false;
    void loadedFrom(pending.research_status(projectId)).then((next) => {
      if (!gone) setLoaded(next);
    });
    return () => {
      gone = true;
    };
  }, [pending, projectId]);

  if (loaded.state === "loading") return null;
  if (loaded.state === "unavailable") return <NotAvailable text={H.research.limitsUnavailable} testId="research-limits-unavailable" />;
  if (loaded.state === "failed") return <ApiErrorCard error={loaded.error} />;
  const status = loaded.value;
  const caps = capsOf(status);

  const change = (name: CapName, value: number | null) => {
    if (value === null) return;
    const wanted = Math.round(value);
    if (wanted === caps[name]) return;
    setNotRaised(false);
    void run(async () => {
      try {
        const answer = await pending.research_caps_set(projectId, { ...NO_CAPS, [name]: wanted });
        setLoaded({ state: "ready", value: answer.status });
        setNotRaised(!answer.changed && wanted > caps[name]);
      } finally {
        setAnswers((count) => count + 1);
      }
    });
  };

  const field = (name: CapName, min: number, note: string | null, step = 1) => {
    const ceiling = status.cap_ceilings[name];
    return (
      <Row key={name} label={H.research.caps[name]} top>
        <div className="space-y-1">
          <NumberField
            key={`${name}-${answers}`}
            label={H.research.caps[name]}
            stepper
            min={min}
            max={ceiling}
            step={step}
            value={caps[name]}
            disabled={busy}
            onValueCommitted={(value) => {
              change(name, value);
            }}
            data-testid={`research-cap-${name}`}
          />
          {note ? <p className="t-caption text-app-text-2">{note}</p> : null}
          <p className="t-caption text-app-text-2" data-testid={`research-cap-${name}-room`}>
            {caps[name] >= ceiling ? H.research.atCeiling(ceiling) : H.research.upTo(ceiling)}
          </p>
          {caps[name] > status.cap_defaults[name] ? (
            <p className="t-caption max-w-[60ch] text-app-text-2" data-testid={`research-cap-${name}-cost`}>
              {name === "room_kb" ? status.room_cost : status.raised_cap_cost}
            </p>
          ) : null}
        </div>
      </Row>
    );
  };

  return (
    <div className="space-y-3" data-testid="research-limits">
      {field("searches_per_message", 1, H.research.perMessage)}
      {field("fetches_per_message", 0, H.research.perMessage)}
      {field("searches_per_project", 1, H.research.used(status.searches_used, status.searches_cap))}
      {field("fetches_per_project", 0, H.research.used(status.fetches_used, status.fetches_cap))}
      {field(
        "room_kb",
        256,
        H.research.storedUsed(Math.round(status.result_bytes / 1024), Math.round(status.result_bytes_cap / 1024)),
        64,
      )}
      <p className="t-caption max-w-[60ch] text-app-text-2">{H.research.raiseNote}</p>
      {notRaised ? (
        <p className="t-ui text-app-text-2" role="status" data-testid="research-not-raised">
          {H.research.notRaised}
        </p>
      ) : null}
      {error ? <ApiErrorCard error={error} /> : null}
    </div>
  );
}

/**
 * Listening to a linked printer whenever the window is open: asked once when the window
 * opens; starts the core's supervised, subscribe-only session when the printer is linked and
 * nothing listens yet. Shows nothing: the printer chip and the Settings card say how it goes.
 */
export function PrinterListening() {
  const pending = usePending();
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    Promise.resolve()
      .then(() => pending.printer_lan_get())
      .then((setup) => (setup.linked && !setup.watching ? pending.printer_watch_start() : null))
      .catch(() => {
        // A shell without the printer commands, or a setup only the person can mend: the
        // Settings card says what is missing.
      });
  }, [pending]);
  return null;
}

/**
 * The one line that says which web research limits moved to new defaults: asked for once when
 * the window opens (the core answers it once, here or at a terminal), shown until dismissed.
 */
export function ResearchLimitsNotice() {
  const pending = usePending();
  const [notice, setNotice] = useState<string | null>(null);
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    Promise.resolve()
      .then(() => pending.research_limits_notice())
      .then(setNotice, () => {
        // A shell that does not carry it has nothing to tell.
      });
  }, [pending]);
  if (!notice) return null;
  return (
    <div className="t-ui flex items-start gap-3 border-b border-app-line bg-app-raised px-4 py-2" role="status" data-testid="research-limits-notice">
      <StatusIcon kind="note" className="mt-px" />
      <span className="min-w-0 flex-1">{notice}</span>
      <Button
        variant="ghost"
        size="sm"
        data-testid="research-limits-notice-dismiss"
        onClick={() => {
          setNotice(null);
        }}
      >
        {H.research.noticeDismiss}
      </Button>
    </div>
  );
}

/**
 * Who runs the web searches, the chosen service's key, and last the person's agreement: one
 * component for Settings, AI model, and for the first-start page. It shows what is stored
 * and stores nothing until the person acts; a saved key is not an agreement.
 */
export function ResearchChoice({
  builtInReason = null,
  providerKey = null,
  onUnsaved,
}: {
  /** Said in place of the core's reason while the AI provider's own search cannot be chosen. */
  builtInReason?: string | null;
  /** The stored AI provider: what can be chosen is read again when it changes. */
  providerKey?: string | null;
  /** Told whether a typed key is not saved. */
  onUnsaved?: (unsaved: boolean) => void;
}) {
  const pending = usePending();
  const [loaded, setLoaded] = useState<Loaded<SearchSourceOption[]>>({ state: "loading" });
  const [declined, setDeclined] = useState(false);
  const [asking, setAsking] = useState(false);
  const [draft, setDraft] = useState(false);
  const [dropped, setDropped] = useState(false);
  const { busy, error, run } = useAction();

  const fetchOptions = useCallback(() => loadedFrom(pending.research_source_options()), [pending]);
  const read = async () => {
    setLoaded(await fetchOptions());
  };

  useEffect(() => {
    let gone = false;
    void fetchOptions().then((next) => {
      if (!gone) setLoaded(next);
    });
    return () => {
      gone = true;
    };
  }, [fetchOptions, providerKey]);

  const onDraft = useCallback(
    (unsaved: boolean) => {
      setDraft(unsaved);
      if (unsaved) setDropped(false);
      onUnsaved?.(unsaved);
    },
    [onUnsaved],
  );

  const options = loaded.state === "ready" ? loaded.value : [];
  const optionOf = (source: SearchSource) => options.find((option) => option.source === source) ?? null;
  const chosen = options.find((option) => option.chosen) ?? null;
  const off = loaded.state !== "ready" || busy;
  const service = serviceOf(chosen?.source);
  // Saved keys of the services that are not chosen: each can go without choosing it.
  const otherKeys = options
    .filter((option) => !option.chosen && option.key_present && !option.key_from_environment && option.key_store !== "environment")
    .map((option) => serviceOf(option.source))
    .filter((one) => one !== null);

  return (
    <div className="space-y-3" data-testid="research" data-state={loaded.state}>
      <p className="t-ui max-w-[68ch] text-app-text-2">{H.research.why}</p>
      {loaded.state === "unavailable" ? <NotAvailable text={H.research.notAvailable} testId="research-unavailable" /> : null}
      {loaded.state === "failed" ? <ApiErrorCard error={loaded.error} /> : null}

      <Row label={H.research.source} top>
        <RadioGroup
          aria-label={H.research.source}
          value={chosen?.source ?? null}
          disabled={off}
          className="-mx-2"
          onValueChange={(value) => {
            const source = SOURCES.find((one) => one === value);
            if (source === undefined || source === chosen?.source) return;
            setDeclined(false);
            // The field of the service left behind goes, and with it what was typed there.
            setDropped(draft);
            void run(async () => {
              await pending.research_source_set(source);
              await read();
            });
          }}
        >
          {SOURCES.map((source) => {
            const option = optionOf(source);
            const usable = option?.available ?? false;
            const ownKey = serviceOf(source);
            return (
              <Fragment key={source}>
                <RadioRow value={source} disabled={off || !usable}>
                  <span className="block" data-testid={`research-source-${source}`}>
                    <span className={cn("flex flex-wrap items-center gap-2", !usable && "text-app-text-2")}>
                      {H.research.sources[source] ?? source}
                      {option?.suggested ? <Badge tone="accent">{H.research.suggested}</Badge> : null}
                    </span>
                    {option && !option.available && option.reason ? (
                      <span className="block text-app-text-2">
                        {source === "built_in" && builtInReason !== null ? builtInReason : H.research.unavailable(option.reason)}
                      </span>
                    ) : null}
                    {option?.host ? <span className="block text-app-text-2">{H.research.host(option.host)}</span> : null}
                    {option?.keyless && !option.key_present ? <span className="block text-app-text-2">{H.research.keyless}</span> : null}
                    {option && source !== "off" ? (
                      <span className="block text-app-text-2" data-testid={`research-consent-${source}`}>
                        {option.agreed ? H.research.agreed : option.chosen && option.available ? H.research.notAgreed : ""}
                      </span>
                    ) : null}
                  </span>
                </RadioRow>
                {option?.chosen && ownKey !== null ? (
                  <ServiceKey service={ownKey} option={option} disabled={off} onChanged={read} onDraft={onDraft} run={run} />
                ) : null}
              </Fragment>
            );
          })}
        </RadioGroup>
        {otherKeys.map((one) => (
          <div key={one} className="flex flex-wrap items-center gap-2" data-testid={`research-other-key-${one}`}>
            <p className="t-ui flex-1 text-app-text-2">{H.research.otherKey(SERVICES[one].label)}</p>
            <Button
              variant="outline"
              size="sm"
              disabled={off}
              aria-label={`${H.research.keyRemove}: ${H.research.key(SERVICES[one].label)}`}
              data-testid={`research-other-key-${one}-remove`}
              onClick={() => {
                void run(async () => {
                  await pending.search_key_delete(one);
                  await read();
                });
              }}
            >
              {H.research.keyRemove}
            </Button>
          </div>
        ))}
      </Row>
      {dropped ? (
        <p className="t-ui text-app-text-2" role="status" data-testid="research-key-dropped">
          {H.research.keyDropped}
        </p>
      ) : null}
      {error ? <ApiErrorCard error={error} /> : null}

      {/* The agreement for the chosen source: asked in the shell's own dialog, never here. */}
      <Row label="" top>
        <div className="space-y-1.5">
          {chosen?.source === "off" ? (
            <p className="t-ui text-app-text-2">{H.research.offNote}</p>
          ) : chosen?.agreed ? (
            <Button
              variant="outline"
              size="sm"
              disabled={off}
              data-testid="research-turn-off"
              onClick={() => {
                void run(async () => {
                  await pending.research_consent_withdraw();
                  await read();
                });
              }}
            >
              {H.research.turnOff}
            </Button>
          ) : (
            <>
              {service !== null && chosen?.key_present && !chosen.key_from_environment ? (
                <p className="t-ui" data-testid="research-key-turn-on">
                  {H.research.keySavedTurnOn(SERVICES[service].label)}
                </p>
              ) : null}
              <Button
                variant="outline"
                size="sm"
                disabled={off || chosen === null || !chosen.available}
                data-testid="research-turn-on"
                onClick={() => {
                  if (chosen === null) return;
                  setDeclined(false);
                  setAsking(true);
                  void run(async () => {
                    try {
                      const answer = await pending.research_consent_ask(chosen.source);
                      setLoaded({ state: "ready", value: answer.options });
                      setDeclined(!answer.agreed);
                    } finally {
                      setAsking(false);
                    }
                  });
                }}
              >
                {H.research.turnOn}
              </Button>
              {asking ? (
                <p className="t-ui max-w-[60ch]" role="status" data-testid="research-asking">
                  {H.research.asking}
                </p>
              ) : (
                <p className="t-caption max-w-[60ch] text-app-text-2">{H.research.turnOnNote}</p>
              )}
            </>
          )}
          {declined ? (
            <p className="t-ui text-app-text-2" role="status" data-testid="research-declined">
              {H.research.notAgreedNow}
            </p>
          ) : null}
        </div>
      </Row>
    </div>
  );
}

/**
 * Settings, AI model: who runs the web searches, its key, the person's agreement, and the
 * limits of `projectId`, the project the person came from.
 */
export function ResearchSection({ projectId = null, providerKey = null }: { projectId?: string | null; providerKey?: string | null }) {
  return (
    <>
      <Sub>{H.research.title}</Sub>
      <div className={CARD}>
        <ResearchChoice providerKey={providerKey} />
      </div>
      <Sub>{H.research.limits}</Sub>
      <div className={CARD} data-testid="research-limits-card">
        {projectId ? <ResearchLimits projectId={projectId} /> : <p className="t-ui max-w-[68ch] text-app-text-2">{H.research.limitsNoProject}</p>}
      </div>
    </>
  );
}
