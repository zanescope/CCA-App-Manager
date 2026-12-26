import { useState } from "react";
import type { SwitchPreview } from "../../shared/ipc/generated";

type Sessions = NonNullable<SwitchPreview["claudeSessions"]>;
type Side = "source" | "target";

export function useSessionTicket(preview?: SwitchPreview | null) {
  const [choices, setChoices] = useState<{ receipt: string; source?: string; target?: string }>();
  const receipt = preview?.confirmation ?? "";
  const options = preview?.claudeSessions;
  const selected = choices?.receipt === receipt ? choices : { receipt };
  const token = (side: Side) => {
    const rows = options?.[side] ?? [];
    return rows.length === 1 ? rows[0].token : rows.find((row) => row.token === selected[side])?.token;
  };
  const source = token("source");
  const target = token("target");
  // Both tokens are opaque capabilities from this preview. Neither selects a
  // path. The native service checks the inventory again before the commit.
  const ticket = !options ? receipt : source && target ? [receipt, source, target].join(".") : null;
  return {
    ticket,
    choose: (side: Side, value: string) => setChoices({ ...selected, [side]: value }),
    selected,
  };
}

export function ClaudeSessionPicker({ options, selection, hidden }: {
  options: Sessions;
  selection: ReturnType<typeof useSessionTicket>;
  hidden: boolean;
}) {
  return (
    <>
      <p>只同步所选账号与组织之间的 Claude Code 会话。请核对来源和目标，避免跨账号复制对话。</p>
      {(["source", "target"] as const).map((side) => (
        <fieldset key={side}>
          <legend>{side === "source" ? "同步来源" : "同步目标"}</legend>
          {options[side].map((row, index) => (
            <label key={row.token} className="check-row">
              {options[side].length > 1 && (
                <input type="radio" name={"claude-session-" + side}
                  checked={selection.selected[side] === row.token}
                  onChange={() => selection.choose(side, row.token)} />
              )}
              {hidden ? "账号组 " + (index + 1) : row.label}
              {" · "}{row.sessions} 个会话
              {row.lastActivityMs > 0 && !hidden && " · 最近活动 " + new Date(row.lastActivityMs).toLocaleString()}
            </label>
          ))}
        </fieldset>
      ))}
    </>
  );
}
