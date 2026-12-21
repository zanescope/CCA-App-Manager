import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import type { ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientExtensionsBlockProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  actions: Pick<
    LocalizationController,
    "handleApplyClaudeCodeStatusline" | "handleRemoveClaudeCodeStatusline"
  >;
}

export function ClientExtensionsBlock({
  client,
  scan,
  actions,
}: ClientExtensionsBlockProps) {
  if (client !== "claude" || !scan?.claude.cliDetected) {
    return null;
  }

  return (
    <div className="stack-xs">
      <div className="extension-row" role="group" aria-label="Claude Code 状态栏">
        <div>
          <div className="extension-title">Claude Code 状态栏</div>
          <div className="inline-tip">在终端底部显示当前线路状态</div>
        </div>
        <div className="card-actions mt-0">
          <BusyButton
            busyKey="claude:StatusLine"
            className="btn btn-sm"
            onAction={actions.handleApplyClaudeCodeStatusline}
          >
            启用原生状态栏
          </BusyButton>
          <BusyButton
            busyKey="claude:StatusLine"
            className="btn btn-text"
            onAction={actions.handleRemoveClaudeCodeStatusline}
          >
            移除
          </BusyButton>
        </div>
      </div>
    </div>
  );
}
