import type { DimensionRule } from "../formal";
import { S } from "../strings";
import { useStudioUi } from "../ui";

/** Shared by saved Proof and a refused attempt. Links only move focus. */
export function RuleDetails({ rule, readOnly = false }: { rule: DimensionRule; readOnly?: boolean }) {
  const R = S.rules;
  return (
    <div className="t-caption space-y-1 break-words text-app-text-2" data-testid="rule-evidence">
      {rule.expression ? <code className="block rounded-control bg-app-hover px-2 py-1 text-app-text">{rule.expression}</code> : null}
      {rule.offsets ? <p className="font-medium text-app-text">{rule.offsets}</p> : null}
      {rule.sides ? <p className="num">{rule.sides}</p> : null}
      {rule.nominal ? <p>{rule.nominal}</p> : null}
      {rule.varying.length > 0 ? <p>{R.varies} · {rule.varying.join(", ")}</p> : null}
      {rule.blocked && !rule.precisionLost && rule.conflicts.length === 0 && rule.suggestion.length === 0 ? <p>{R.unresolved}</p> : null}
      {rule.conflicts.length > 0 ? <p className="text-app-fail">{R.conflicts} · {rule.conflicts.join(", ")}</p> : null}
      {rule.example.length > 0 ? <p>{R.witness} · {rule.example.join(", ")}</p> : null}
      {rule.suggestion.length > 0 ? <p>{R.proposed} · {rule.suggestion.join(", ")}</p> : null}
      {!readOnly && rule.choices.length > 0 ? (
        <div className="flex flex-wrap gap-x-3">
          {rule.choices.map(({ name, label }) => (
            <button type="button" key={name} className="min-h-7 rounded-tag text-left text-app-accent underline-offset-2 hover:underline"
              onClick={() => useStudioUi.getState().scrollTo({ choice: name })}>
              {R.inspect(label)}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
