// Rebuild this view from the version on stage and its actual parent. Reopening
// or undoing an edit should always give the same evidence as the saved result.
import { ChevronDown, ChevronRight } from "lucide-react";
import { useMemo, useState } from "react";

import type { EngineResult, ProvenGuess } from "@/lib/core";

import { StatusIcon } from "../bits";
import { currentOf } from "../chats";
import { useHotend } from "../context";
import { partWords, sized } from "../format";
import { requirementReview, requirementState, sourceName } from "../requirements";
import { versionOf } from "../store";
import { S } from "../strings";
import { useStudioUi } from "../ui";

export function Requirements({ result, proven, look }: {
  result: EngineResult;
  proven: readonly ProvenGuess[];
  look: number | null;
}) {
  const parent = useHotend((state) => versionOf(state.project, look ?? currentOf(state.project))?.parent ?? null);
  const before = useHotend((state) => parent === null ? undefined : state.results[parent]);
  const { entries, changes, toMeasure } = useMemo(() => requirementReview(result, proven, before), [result, proven, before]);
  const [show, setShow] = useState(false);
  if (!entries.length && !changes.length) return null;
  const R = S.requirements;
  return (
    <div className="mb-1 rounded-control border border-app-line" data-testid="requirements">
      <button type="button" aria-expanded={show} onClick={() => setShow(!show)}
        className="t-caption flex min-h-8 w-full flex-wrap items-center gap-x-1 rounded-control px-2 py-1 text-left hover:bg-app-hover">
        {show ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
        <span className="min-w-0 flex-1 text-app-text">{R.count(entries.length, toMeasure)}</span>
        {changes.length > 0 ? <span className="text-app-accent">{R.changed(changes.length)}</span> : null}
      </button>
      {show ? (
        <div className="divide-y divide-app-line px-2 pb-1 break-words">
          {parent !== null && changes.length > 0 ? (
            <div className="t-caption space-y-1 py-2" data-testid="requirement-changes">
              <h3 className="font-medium text-app-text">{R.since(parent)}</h3>
              {changes.map(({ label, detail }, index) => (
                <p key={index} className="text-app-text-2"><span className="text-app-text">{label}</span> · {detail}</p>
              ))}
            </div>
          ) : null}
          {entries.map(({ id, line, inputs, target, actual, source, measure, gauge }) => (
            <div key={id} data-testid={`requirement-${id}`} className="t-caption py-1.5 text-app-text-2">
              <button type="button" aria-label={R.titleFor(partWords(id))} className="t-ui flex min-h-7 w-full items-center gap-1.5 rounded-tag text-left text-app-text hover:text-app-accent"
                onClick={() => {
                  const ui = useStudioUi.getState();
                  ui.toggleLine(`group:${line.group}`, true);
                  ui.toggleLine(line.key, true);
                  ui.scrollTo({ line: line.key });
                }}>
                <StatusIcon kind={line.icon} />
                <span className="min-w-0 flex-1">{partWords(id)}</span>
                <ChevronRight className="size-3.5" />
              </button>
              <p>{requirementState(line, measure, gauge)}{target ? ` · ${target}` : ""}</p>
              {actual ? <p>{R.calculated(actual)}</p> : null}
              {gauge ? <p>{R.gauge}</p> : null}
              {!inputs.length ? <p>{source}</p> : null}
              {inputs.map(({ size, measure: needed, evidence }) => {
                const words = R.sizeSource(size.label, sized(size.value, size.unit), evidence ? R.print : sourceName(size.provenance, size.source));
                return needed ? (
                  <button type="button" key={size.name} aria-label={R.measure(size.label)}
                    className="block min-h-7 w-full rounded-tag text-left text-app-accent underline-offset-2 hover:underline"
                    onClick={() => {
                      const ui = useStudioUi.getState();
                      ui.openSizeRow(size.name, true);
                      ui.scrollTo("measure");
                    }}>{words}</button>
                ) : <p key={size.name} className="py-0.5">{words}</p>;
              })}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
