import { useId } from "react";
import { useNavigate } from "react-router";

import { Button } from "@/components/ui/button";

import { chatLock, currentOf } from "../chats";
import { useHotend } from "../context";
import { canSplitForPrint } from "../proof";
import { versionOf } from "../store";
import { S } from "../strings";

/** The same explicit action appears at the failed check and in blocked preparation.
 * A successful copy opens in Design for inspection, with no print or assistant request. */
export function SplitCopy() {
  const navigate = useNavigate();
  const help = useId();
  const project = useHotend((state) => state.project);
  const look = useHotend((state) => state.look);
  const version = look ?? currentOf(project);
  const result = useHotend((state) => version === null ? undefined : state.results[version]);
  const locked = useHotend((state) => state.rebuild !== null || state.run?.status === "running" || chatLock(state) !== null);
  const splitting = useHotend((state) => state.splitting);
  const create = useHotend((state) => state.splitForPrint);
  // Later versions can change the seams. Attribute the original split to its immutable seed.
  const notice = versionOf(project, 1)?.origin === "print_variant" ? (
    <p className="t-ui pt-2 text-app-text-2">{version === 1 ? S.split.limits : S.split.derived}</p>
  ) : null;
  if (version === null || look !== null || locked || !canSplitForPrint(result)) return notice;

  const split = async () => {
    const copy = await create();
    if (copy) void navigate(`/hotend/p/${copy.id}/design`);
  };
  return (
    <div className="space-y-2 pt-2">
      {notice}
      <div className="t-ui space-y-1 text-app-text-2" id={help}>
        <p>{S.split.explain(version)}</p>
        <p>{S.split.limits}</p>
      </div>
      <Button size="sm" variant="outline" aria-describedby={help} aria-busy={splitting} disabled={splitting} onClick={() => void split()}>
        {splitting ? S.split.creating : S.split.create}
      </Button>
    </div>
  );
}
