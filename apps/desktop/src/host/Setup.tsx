// Setup (DESIGN_SPEC 4.1): one page, its sections in any order, no step counter. The
// health check starts by itself when the page opens. Only the AI and the check hold
// "Start designing" back. Settings opens the page again; opening it stores nothing.
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";

import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import type { ProviderSettings } from "@/lib/core";
import { ApiErrorCard } from "@/hotend/bits";
import { useHotend } from "@/hotend/context";
import { EXAMPLE_CODE } from "@/hotend/example";
import { S } from "@/hotend/strings";

import { BrandMark } from "./BrandMark";
import { useCore, useHost, useHostStore } from "./core-context";
import { failedRequired } from "./health";
import { PrinterLanFields, ResearchChoice } from "./pending-sections";
import { reviewerOf, reviewReceiver } from "./reviewer";
import { AiSection, Card, firstModel, healthCounts, HealthRows, MaterialSelect, NozzleSelect, PlateSelect, PrinterIntro, Row } from "./sections";
import { printTarget } from "./print-target";
import { H } from "./strings";

export function Setup() {
  const navigate = useNavigate();
  const client = useCore();
  const store = useHostStore();
  const settings = useHost((state) => state.settings);
  const target = printTarget(settings?.printer_id);
  const doctor = useHost((state) => state.doctor);
  const doctorBusy = useHost((state) => state.doctorBusy);
  const openExample = useHotend((state) => state.openExample);
  const hotendError = useHotend((state) => state.error);
  const linked = useHotend((state) => state.printerLan?.linked ?? false);

  const [provider, setProvider] = useState<ProviderSettings | null>(null);
  const [stored, setStored] = useState<boolean | null>(null);
  const [busy, setBusy] = useState<"start" | "example" | null>(null);
  const [searchUnsaved, setSearchUnsaved] = useState(false);
  const [printerUnsaved, setPrinterUnsaved] = useState(false);

  useEffect(() => {
    void store.getState().checkComputer();
  }, [store]);

  // The settings' provider when one is chosen; otherwise the first, with its first model.
  const chosen = provider ?? settings?.provider ?? { kind: "anthropic" as const, model: firstModel("anthropic") };
  const review = settings && reviewerOf(settings);
  const receiver = review && reviewReceiver(review, chosen);
  const failed = failedRequired(doctor);
  const hasModel = chosen.model.trim() !== "";
  const hasKey = chosen.kind === "ollama" || stored === true;
  const ready = failed === null && hasModel && hasKey && doctor !== null && !doctorBusy;
  const missing = failed ? null : !hasModel ? H.setup.missingProvider : !hasKey ? H.setup.missingKey : null;

  // Saving a key for a provider is choosing that provider. The page stays open.
  const keySaved = () => {
    if (hasModel) void store.getState().change({ provider: { kind: chosen.kind, model: chosen.model.trim() } });
  };
  // Until a provider is stored its own search cannot be chosen: what to do first.
  const builtInReason =
    settings?.provider || chosen.kind === "ollama" ? null : stored === true ? H.setup.researchStartFirst : H.setup.researchKeyFirst;

  const start = async () => {
    if (!ready || busy !== null) return;
    setBusy("start");
    const saved = await store.getState().change({ provider: { kind: chosen.kind, model: chosen.model.trim() } });
    setBusy(null);
    if (saved) void navigate("/hotend");
  };
  const example = async () => {
    if (failed || busy !== null) return;
    setBusy("example");
    const project = await openExample(S.home.exampleName, EXAMPLE_CODE, S.home.exampleNote);
    setBusy(null);
    if (project) void navigate(`/hotend/p/${project.id}/design`);
  };

  return (
    <div className="app-scroll h-full overflow-y-auto" data-testid="setup">
      <div className="mx-auto w-full max-w-[720px] space-y-6 px-6 pt-10 pb-12">
        <header className="space-y-1.5">
          <h1 className="t-display flex items-center gap-3">
            <BrandMark size={28} className="shrink-0" decorative />
            {H.setup.title}
          </h1>
          <p className="t-body text-app-text-2">{H.setup.line}</p>
        </header>

        <Card title={H.setup.ai}>
          <p className="t-ui text-app-text-2">{H.ai.intro}</p>
          <AiSection value={chosen} onChange={setProvider} onStored={setStored} onKeySaved={keySaved} scripted={client.transport === "bridge"} />
          {receiver ? (
            <p className="t-caption max-w-[68ch] text-app-text-2" data-testid="setup-reviewer">
              {review?.selective ? `${H.reviews.selectiveOn} ` : null}
              {receiver.kind === "ollama"
                ? H.reviews.localReceives
                : review?.provider || review?.selective ? H.reviews.receives(H.providers[receiver.kind]) : H.reviews.firstStart}
              {review?.selective && receiver.kind !== "ollama" ? ` ${H.reviews.spends}` : null}
            </p>
          ) : null}
        </Card>

        <Card title={H.setup.research}>
          <ResearchChoice builtInReason={builtInReason} providerKey={settings?.provider?.kind ?? null} onUnsaved={setSearchUnsaved} />
          <p className="t-caption text-app-text-2">{H.setup.researchLater}</p>
        </Card>

        <Card title={H.setup.printer}>
          <PrinterIntro linked={linked} />
          <Row label={H.printer.material}>
            <MaterialSelect />
          </Row>
          {target.sliceOnly ? null : (
            <>
              <Row label={H.printer.plate} top>
                <div className="space-y-1.5">
                  <PlateSelect />
                  <p className="t-caption max-w-[60ch] text-app-text-2">{H.setup.plateNote}</p>
                </div>
              </Row>
              <Row label={H.printer.nozzle} top>
                <NozzleSelect />
              </Row>
              <div className="border-t border-app-line pt-3">
                <PrinterLanFields firstStart onUnsaved={setPrinterUnsaved} />
              </div>
            </>
          )}
        </Card>

        <Card
          title={H.setup.computer}
          aside={doctor && !doctorBusy ? <span className="t-caption num text-app-text-2">{healthCounts(doctor)}</span> : null}
        >
          <HealthRows report={doctor} busy={doctorBusy} />
        </Card>

        <div className="space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-4">
            <Button disabled={!ready || busy !== null} onClick={() => void start()} data-testid="setup-start">
              {busy === "start" ? <Spinner /> : null}
              {H.setup.start}
            </Button>
            <Button variant="link" className="text-app-accent" disabled={failed !== null || busy !== null} onClick={() => void example()} data-testid="setup-example">
              {busy === "example" ? <Spinner /> : null}
              {busy === "example" ? S.home.exampleBuilding : H.setup.example}
            </Button>
          </div>
          {failed ? (
            <div role="alert" className="t-ui space-y-1" data-testid="setup-fails-closed">
              <p className="text-app-text">{H.setup.failsClosed}</p>
              {failed.fix ? <p className="text-app-text-2">{failed.fix}</p> : null}
            </div>
          ) : missing && doctor !== null ? (
            <p className="t-ui text-app-text-2" data-testid="setup-missing">
              {missing}
            </p>
          ) : null}
          {searchUnsaved || printerUnsaved ? (
            <p className="t-ui text-app-text-2" data-testid="setup-unsaved">
              {H.setup.unsaved}
            </p>
          ) : null}
          {hotendError ? <ApiErrorCard error={hotendError} /> : null}
        </div>
      </div>
    </div>
  );
}
