// The printer's camera (PROTOCOL, "camera"): the card in Settings, Printer; the one offer to
// set it up; and the pictures of a followed print in the print panel, which play one after
// another like a timelapse. Capture and sending pictures to an AI provider require
// separate choices. Every view here takes its data and actions as
// props, and the wired components below pass the core's commands.
import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { Switch } from "@/components/ui/switch";
import {
  toApiError,
  type ApiError,
  type CameraDecoder,
  type CameraLook,
  type CameraPicture,
  type CameraSettings,
  type PrintCameraPictures,
  type PrintJob,
  type ProviderSettings,
  type Settings,
} from "@/lib/core";
import { useCore, useHost } from "@/host/core-context";
import { H } from "@/host/strings";

import { ApiErrorCard, OutsideLink, StatusIcon } from "./bits";
import { useHotend } from "./context";

const CARD = "rounded-card border border-app-line bg-app-raised p-4";
const COUNTS = ["3", "5", "10"] as const;

/** The settings' camera, or its defaults for settings saved before it existed. */
export function cameraOf(settings: Settings | null): CameraSettings {
  return settings?.camera ?? { enabled: false, ai_check: false, ai_checks_per_print: 5, offer_dismissed: false };
}

function time(ms: number): string {
  return new Date(ms).toLocaleTimeString();
}

function png(base64: string): string {
  return `data:image/png;base64,${base64}`;
}

export type CameraCardActions = {
  /** Saves a change of the camera's settings; false when it was not saved. */
  change(next: CameraSettings): Promise<boolean>;
  /** Fetches Cisco's decoder and its licence; where the decoder stands then. */
  fetch(): Promise<CameraDecoder>;
  remove(): Promise<CameraDecoder>;
  take(): Promise<CameraPicture>;
  /** Opens Cisco's licence page in the browser. */
  licence(): Promise<unknown>;
};

/** The camera card: the switch, the AI check, the decoder, a picture now. */
export function CameraCardView({
  camera,
  decoder,
  provider,
  linked,
  actions,
}: {
  camera: CameraSettings;
  decoder: CameraDecoder | null;
  provider: ProviderSettings | null;
  linked: boolean;
  actions: CameraCardActions;
}) {
  // What a fetch or a removal left, for as long as the decoder given is the one it changed.
  const [removed, setRemoved] = useState<{ from: CameraDecoder | null; to: CameraDecoder } | null>(null);
  const shown = removed !== null && removed.from === decoder ? removed.to : decoder;
  const [fetching, setFetching] = useState(false);
  // One fetch at a time: a click while one runs does nothing, before any re-render too.
  const fetchingNow = useRef(false);
  // Cisco's licence comes inside the decoder's record; shown while the decoder is ready.
  const licenceText = shown?.status === "ready" ? shown.licence : null;
  const [picture, setPicture] = useState<CameraPicture | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const ready = shown?.status === "ready" && shown.helper_found;
  const run = async (step: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await step();
    } catch (thrown) {
      setError(toApiError(thrown));
    } finally {
      setBusy(false);
    }
  };
  const providerName = provider ? (H.providers[provider.kind] ?? provider.kind) : null;
  const canCheck = !!providerName && !!shown?.look_cost;
  const disclosure = !provider || !providerName
    ? H.camera.aiNoModel
    : !shown
      ? H.camera.aiUnknown
      : !canCheck
        ? H.camera.aiNoPictures
        : H.camera.aiSharing(providerName, provider.model, camera.ai_checks_per_print);
  return (
    <div className={`${CARD} space-y-3`} data-testid="camera-card">
      <p className="t-ui max-w-[68ch] text-app-text-2">{H.camera.why}</p>
      <label className="t-ui-strong flex items-center gap-3">
        <Switch
          checked={camera.enabled}
          disabled={busy}
          data-testid="camera-switch"
          onCheckedChange={(enabled: boolean) => void run(async () => void (await actions.change({ ...camera, enabled, ai_check: false })))}
        />
        {H.camera.use}
      </label>
      <p className="t-ui max-w-[68ch] text-app-text-2" data-testid="camera-state">
        {camera.enabled ? H.camera.on : H.camera.off}
      </p>
      {camera.enabled ? (
        <div className="space-y-1" data-testid="camera-notes">
          <p className="t-ui max-w-[68ch] text-app-text-2">{H.camera.liveView}</p>
          <p className="t-ui max-w-[68ch] text-app-text-2">{H.camera.room}</p>
        </div>
      ) : null}
      {camera.enabled ? (
        // Shown the moment the camera is switched on: where its pictures would go.
        <div className="space-y-2 border-t border-app-line pt-3" data-testid="camera-ai">
          <p className="t-ui max-w-[68ch] text-app-text-2" id="camera-ai-sharing" data-testid="camera-ai-sharing">
            {disclosure}
          </p>
          <label className="t-ui-strong flex items-center gap-3">
            <Switch
              checked={camera.ai_check}
              disabled={busy || (!camera.ai_check && !canCheck)}
              aria-describedby="camera-ai-sharing"
              data-testid="camera-ai-switch"
              onCheckedChange={(ai_check: boolean) => void run(async () => void (await actions.change({ ...camera, ai_check })))}
            />
            {H.camera.aiCheck}
          </label>
          {canCheck ? (
            <>
              <p className="t-ui max-w-[68ch] text-app-text-2" data-testid="camera-ai-state">
                {camera.ai_check ? H.camera.aiOn : H.camera.aiOff}
              </p>
              <p className="t-ui max-w-[68ch] text-app-text-2" data-testid="camera-ai-cost">{shown.look_cost}</p>
              <p className="t-caption max-w-[68ch] text-app-text-2">{H.camera.aiSize}</p>
            </>
          ) : null}
          {camera.ai_check ? (
            <div className="flex items-center gap-3">
              <span className="t-ui text-app-text-2">{H.camera.checks}</span>
              <Segmented
                label={H.camera.checks}
                size="sm"
                value={String(camera.ai_checks_per_print) as (typeof COUNTS)[number]}
                segments={COUNTS.map((count) => ({ value: count, label: count }))}
                onChange={(count) => void run(async () => void (await actions.change({ ...camera, ai_checks_per_print: Number(count) })))}
              />
            </div>
          ) : null}
        </div>
      ) : null}
      <div className="space-y-2 border-t border-app-line pt-3" data-testid="camera-decoder">
        <p className="t-ui-strong">{H.camera.decoder}</p>
        {shown ? (
          <>
            <p className="t-ui max-w-[68ch] text-app-text-2" data-testid="camera-decoder-state" data-status={shown.status}>
              {shown.status === "ready"
                ? H.camera.ready
                : shown.status === "differs"
                  ? H.camera.differs
                  : shown.status === "not_available"
                    ? H.camera.notAvailable
                    : H.camera.notFetched}
            </p>
            {!shown.helper_found ? <p className="t-ui text-app-text-2">{H.camera.noHelper}</p> : null}
            {/* Cisco's own sentence, wherever the decoder is controlled. */}
            <p className="t-ui" data-testid="camera-notice">
              {shown.notice}
            </p>
            <details className="t-ui" data-testid="camera-licence">
              <summary className="cursor-default text-app-text-2">{H.camera.licence}</summary>
              <div className="space-y-2 pt-2">
                <p className="max-w-[68ch] text-app-text-2">{H.camera.patent}</p>
                <OutsideLink variant="outline" size="sm" testId="camera-licence-page" open={() => actions.licence()}>
                  {H.camera.licencePage}
                </OutsideLink>
                {licenceText ? (
                  <div className="space-y-1" data-testid="camera-licence-fetched">
                    <p className="text-app-text-2">{H.camera.licenceFetched}</p>
                    <pre className="t-caption max-h-64 max-w-[68ch] overflow-auto whitespace-pre-wrap rounded-tag border border-app-line p-2" data-testid="camera-licence-text">
                      {licenceText}
                    </pre>
                  </div>
                ) : null}
              </div>
            </details>
            {shown.status === "not_fetched" || shown.status === "differs" ? (
              <div className="space-y-2" data-testid="camera-decoder-fetch-area">
                <p className="t-ui max-w-[68ch] text-app-text-2">{H.camera.fetchWhat}</p>
                <Button
                  size="sm"
                  disabled={busy}
                  data-testid="camera-decoder-fetch"
                  onClick={() => {
                    if (fetchingNow.current) return;
                    fetchingNow.current = true;
                    void run(async () => {
                      setFetching(true);
                      try {
                        setRemoved({ from: decoder, to: await actions.fetch() });
                      } finally {
                        setFetching(false);
                        fetchingNow.current = false;
                      }
                    });
                  }}
                >
                  {fetching ? H.camera.fetching : H.camera.fetch}
                </Button>
              </div>
            ) : null}
            {shown.status === "ready" || shown.status === "differs" ? (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                data-testid="camera-decoder-remove"
                onClick={() => void run(async () => setRemoved({ from: decoder, to: await actions.remove() }))}
              >
                {H.camera.remove}
              </Button>
            ) : null}
          </>
        ) : null}
      </div>
      {camera.enabled ? (
        <div className="space-y-2 border-t border-app-line pt-3">
          <Button
            variant="outline"
            size="sm"
            disabled={busy || !ready || !linked}
            data-testid="camera-take"
            onClick={() => void run(async () => setPicture(await actions.take()))}
          >
            {H.camera.take}
          </Button>
          {!ready ? (
            <p className="t-caption text-app-text-2">{H.camera.needsDecoder}</p>
          ) : !linked ? (
            <p className="t-caption text-app-text-2">{H.camera.needsPrinter}</p>
          ) : null}
          {picture ? (
            <figure className="space-y-1" data-testid="camera-picture">
              <img src={png(picture.preview_png_base64)} alt="" className="max-h-64 rounded-tag border border-app-line" />
              <figcaption className="t-caption text-app-text-2">{H.camera.taken(time(picture.taken_at_ms))}</figcaption>
            </figure>
          ) : null}
        </div>
      ) : null}
      {error ? <ApiErrorCard error={error} /> : null}
    </div>
  );
}

/** The camera card in Settings, Printer, with the core's commands. */
export function CameraCard() {
  const client = useCore();
  const settings = useHost((state) => state.settings);
  const change = useHost((state) => state.change);
  const linked = useHotend((state) => state.printerLan?.linked ?? false);
  const [decoder, setDecoder] = useState<CameraDecoder | null>(null);
  // Read again when the model changes: what a look costs comes with the decoder's state.
  const kind = settings?.provider?.kind;
  const model = settings?.provider?.model;
  useEffect(() => {
    let gone = false;
    client.camera_decoder_status().then(
      (status) => {
        if (!gone) setDecoder(status);
      },
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [client, kind, model]);
  const actions: CameraCardActions = {
    change: (next) => change({ camera: next }),
    fetch: () => client.camera_decoder_fetch(),
    remove: () => client.camera_decoder_remove(),
    take: () => client.camera_take_picture(false),
    licence: () => client.open_link("openh264_licence"),
  };
  return (
    <CameraCardView camera={cameraOf(settings)} decoder={decoder} provider={settings?.provider ?? null} linked={linked} actions={actions} />
  );
}

/** The one offer to set the camera up: until it is set up or the offer is dismissed. */
export function CameraOfferView({ onSetUp, onDismiss }: { onSetUp(): void; onDismiss(): void }) {
  return (
    <div className={`${CARD} space-y-2`} data-testid="camera-offer">
      <p className="t-ui flex gap-2">
        <StatusIcon kind="note" className="mt-px" />
        <span className="min-w-0 flex-1">{H.camera.offer}</span>
      </p>
      <div className="flex gap-2">
        <Button size="sm" onClick={onSetUp} data-testid="camera-offer-set-up">
          {H.camera.setUp}
        </Button>
        <Button variant="ghost" size="sm" onClick={onDismiss} data-testid="camera-offer-dismiss">
          {H.camera.notNow}
        </Button>
      </div>
    </div>
  );
}

/** Whether the offer is due: a printer is linked, the camera is off, the offer not dismissed. */
export function offerDue(camera: CameraSettings, linked: boolean): boolean {
  return linked && !camera.enabled && !camera.offer_dismissed;
}

/** The offer, wired: Set up opens the camera card; Not now dismisses it for good. */
export function CameraOffer({ inSettings = false }: { inSettings?: boolean }) {
  const navigate = useNavigate();
  const settings = useHost((state) => state.settings);
  const change = useHost((state) => state.change);
  const linked = useHotend((state) => state.printerLan?.linked ?? false);
  const camera = cameraOf(settings);
  if (settings === null || !offerDue(camera, linked)) return null;
  return (
    <CameraOfferView
      onSetUp={() => {
        if (inSettings) document.getElementById("camera")?.scrollIntoView?.({ block: "start" });
        else void navigate("/settings/printer", { state: { focus: "camera" } });
      }}
      onDismiss={() => void change({ camera: { ...camera, offer_dismissed: true } })}
    />
  );
}

/** A look of the AI check: its reading and the model's sentence in quotes, or why it gave
 *  none. */
function LookLine({ look, at }: { look: CameraLook; at?: number }) {
  const reading = look.reading;
  return (
    <p className="t-ui" data-testid="camera-look" data-reading={reading?.reading ?? look.outcome}>
      {at !== undefined ? <span className="num text-app-text-2">{time(at)} </span> : null}
      {reading ? (
        <>
          <span className="t-ui-strong">
            {H.camera.reading[reading.reading] ?? reading.reading}
            {reading.kind !== "nothing_wrong" ? `: ${H.camera.readingKind[reading.kind] ?? reading.kind}` : ""}
          </span>{" "}
          <q>{reading.sentence}</q>
        </>
      ) : (
        <span className="text-app-text-2">{H.camera.lookFailed[look.outcome] ?? look.outcome}</span>
      )}
    </p>
  );
}

/** A print's camera pictures, playing one after another; one control removes them all. */
export function CameraStripView({ pictures, onDelete }: { pictures: PrintCameraPictures; onDelete(): Promise<void> }) {
  const [index, setIndex] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const count = pictures.stills.length;
  useEffect(() => {
    if (!playing || count < 2) return;
    const timer = setInterval(() => setIndex((at) => (at + 1) % count), 400);
    return () => clearInterval(timer);
  }, [playing, count]);
  // Not playing, the newest picture shows itself.
  const still = pictures.stills[playing ? Math.min(index, count - 1) : count - 1];
  const looked = pictures.stills.filter((each) => each.look !== null);
  const lastModel = looked.at(-1)?.look?.model;
  return (
    <div className="space-y-2" data-testid="camera-strip">
      <p className="t-ui-strong">{H.camera.pictures}</p>
      {pictures.rested ? (
        <p className="t-ui text-app-text-2" data-testid="camera-rested">
          {H.camera.rested}
        </p>
      ) : null}
      {still ? (
        <>
          <figure className="space-y-1">
            <img src={png(still.preview_png_base64)} alt="" className="w-full rounded-tag border border-app-line" data-testid="camera-strip-picture" />
            <figcaption className="t-caption num text-app-text-2" data-testid="camera-strip-caption">
              {H.camera.still(time(still.taken_at_ms), H.camera.moment[still.moment] ?? still.moment, still.layer, still.total_layers)}
            </figcaption>
          </figure>
          <div className="flex flex-wrap items-center gap-2">
            {count > 1 ? (
              <Button variant="outline" size="sm" onClick={() => {
                  setIndex(count - 1);
                  setPlaying((on) => !on);
                }} data-testid="camera-strip-play">
                {playing ? H.camera.pause : H.camera.play}
              </Button>
            ) : null}
            <Button
              variant="ghost"
              size="sm"
              data-testid="camera-strip-delete"
              onClick={() => {
                setPlaying(false);
                setError(null);
                onDelete().catch((thrown: unknown) => setError(toApiError(thrown)));
              }}
            >
              {H.camera.deleteAll}
            </Button>
          </div>
          <p className="t-caption text-app-text-2">{H.camera.deleteNote}</p>
          {looked.length > 0 ? (
            <div className="space-y-1 border-t border-app-line pt-2" data-testid="camera-looks">
              <p className="t-ui-strong">{H.camera.readings}</p>
              {looked.map((each) => (each.look ? <LookLine key={each.sha256} look={each.look} at={each.taken_at_ms} /> : null))}
              {lastModel ? <p className="t-caption text-app-text-2">{H.camera.lookBy(lastModel)}</p> : null}
            </div>
          ) : null}
        </>
      ) : (
        <p className="t-ui text-app-text-2" data-testid="camera-strip-none">
          {H.camera.none}
        </p>
      )}
      {error ? <ApiErrorCard error={error} /> : null}
    </div>
  );
}

/** The least time between two questions for a picture (the core answers each when the next
 *  picture is decoded), and how long Hotend may be in the background before the view stops. */
export const WATCH_LEAST_MS = 80;
export const WATCH_AWAY_MS = 60_000;

/** The watch view of a followed print: closed by default; while open, it asks for the next
 *  picture as soon as the last one came, one at a time, and shows it with its age and the AI
 *  check's readings so far. A failure keeps the last picture with its time, says why in one
 *  line and waits for "Try again". It stops when closed, when the window is away for
 *  [`WATCH_AWAY_MS`] and when the print ends: the core then closes the camera's connection,
 *  because nothing asks any more. Its pictures are shown only: kept nowhere and sent
 *  nowhere. */
export function CameraWatch({
  ended,
  looks,
  take,
}: {
  ended: boolean;
  looks: PrintCameraPictures["stills"];
  take(): Promise<CameraPicture>;
}) {
  const [open, setOpen] = useState(false);
  const [away, setAway] = useState(false);
  const [frame, setFrame] = useState<CameraPicture | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  // Raised by "Try again": the asking starts anew.
  const [attempt, setAttempt] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const watching = open && !ended;
  useEffect(() => {
    if (!watching) return;
    let gone = false;
    let next: ReturnType<typeof setTimeout> | null = null;
    const ask = () => {
      const asked = Date.now();
      take().then(
        (picture) => {
          if (gone) return;
          setFrame(picture);
          setNow(Date.now());
          next = setTimeout(ask, Math.max(0, WATCH_LEAST_MS - (Date.now() - asked)));
        },
        (thrown: unknown) => {
          if (!gone) setFailure(toApiError(thrown).message);
        },
      );
    };
    ask();
    return () => {
      gone = true;
      if (next !== null) clearTimeout(next);
    };
  }, [watching, take, attempt]);
  useEffect(() => {
    if (!watching) return;
    // The age beside the picture goes on when no new one comes.
    const clock = setInterval(() => setNow(Date.now()), 1_000);
    let leave: ReturnType<typeof setTimeout> | null = null;
    const onBlur = () => {
      leave ??= setTimeout(() => {
        setOpen(false);
        setAway(true);
      }, WATCH_AWAY_MS);
    };
    const onFocus = () => {
      if (leave !== null) clearTimeout(leave);
      leave = null;
    };
    window.addEventListener("blur", onBlur);
    window.addEventListener("focus", onFocus);
    return () => {
      clearInterval(clock);
      if (leave !== null) clearTimeout(leave);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("focus", onFocus);
      // Watching ended (closed, away or the print's end): the window keeps no picture either.
      setFrame(null);
      setFailure(null);
    };
  }, [watching]);
  if (ended) return null;
  const looked = looks.filter((each) => each.look !== null);
  return (
    <div className="space-y-2" data-testid="camera-watch">
      <Button
        variant="outline"
        size="sm"
        data-testid="camera-watch-toggle"
        onClick={() => {
          setAway(false);
          setOpen((on) => !on);
        }}
      >
        {open ? H.camera.stopWatching : H.camera.watch}
      </Button>
      {away && !open ? (
        <p className="t-caption text-app-text-2" data-testid="camera-watch-away">
          {H.camera.watchStopped}
        </p>
      ) : null}
      {watching ? (
        <div className="space-y-2" data-testid="camera-watch-view">
          <p className="t-caption max-w-[68ch] text-app-text-2">{H.camera.watchNote}</p>
          {frame?.key_pictures_only ? (
            <p className="t-caption max-w-[68ch] text-app-text-2" data-testid="camera-watch-key-only">
              {H.camera.watchKeyOnly}
            </p>
          ) : null}
          {frame ? (
            <figure className="space-y-1">
              <img
                src={png(frame.preview_png_base64)}
                alt={H.camera.watchAlt(time(frame.taken_at_ms))}
                decoding="sync"
                className="w-full rounded-tag border border-app-line"
                data-testid="camera-watch-picture"
              />
              <figcaption className="t-caption num text-app-text-2" data-testid="camera-watch-time">
                {H.camera.watchTaken(time(frame.taken_at_ms), Math.floor(Math.max(0, now - frame.taken_at_ms) / 1_000))}
              </figcaption>
            </figure>
          ) : failure === null ? (
            <p className="t-caption text-app-text-2">{H.camera.watchWaiting}</p>
          ) : null}
          {failure !== null ? (
            <div className="flex flex-wrap items-center gap-3">
              <p className="t-ui text-app-text-2" data-testid="camera-watch-failure">
                {failure}
              </p>
              <Button
                variant="outline"
                size="sm"
                data-testid="camera-watch-again"
                onClick={() => {
                  setFailure(null);
                  setAttempt((before) => before + 1);
                }}
              >
                {H.camera.watchAgain}
              </Button>
            </div>
          ) : null}
          {looked.length > 0 ? (
            <div className="space-y-1" data-testid="camera-watch-looks">
              <p className="t-ui-strong">{H.camera.readings}</p>
              {looked.map((each) => (each.look ? <LookLine key={each.sha256} look={each.look} at={each.taken_at_ms} /> : null))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** A followed print's camera pictures, read again as the print reports. Nothing while the
 *  camera is off and the print keeps none. */
export function CameraStrip({ job }: { job: PrintJob }) {
  const client = useCore();
  const enabled = useHost((state) => cameraOf(state.settings).enabled);
  const [pictures, setPictures] = useState<PrintCameraPictures | null>(null);
  const progress = job.detail.progress_percent;
  const phase = job.detail.phase;
  // A look worth telling makes the pictures read again.
  const looks = useHotend((state) => state.cameraLooks[job.id] ?? 0);
  useEffect(() => {
    let gone = false;
    client.print_camera_pictures(job.id).then(
      (found) => {
        if (!gone) setPictures(found);
      },
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [client, job.id, progress, phase, looks]);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    let gone = false;
    client.camera_decoder_status().then(
      (status) => {
        if (!gone) setReady(status.status === "ready" && status.helper_found);
      },
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [client]);
  const take = useCallback(() => client.camera_take_picture(true), [client]);
  if (pictures === null || (!enabled && pictures.stills.length === 0)) return null;
  return (
    <div className="space-y-3">
      {enabled && ready ? <CameraWatch ended={job.detail.printer_end !== null} looks={pictures.stills} take={take} /> : null}
      <CameraStripView
        pictures={pictures}
        onDelete={async () => setPictures(await client.print_camera_pictures_delete(job.id))}
      />
    </div>
  );
}
