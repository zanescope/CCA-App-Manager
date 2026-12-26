import { ClientConfirmation } from "./ClientConfirmation";
import type { ClientKey } from "./clientMetadata";

export interface UnverifiedVersionPrompt {
  client: ClientKey;
  clientName: string;
  actionLabel: string;
  signatureFailed: boolean;
  accepting: boolean;
  detectedVersion?: string | null;
}

export interface UnverifiedVersionDialogProps {
  prompt: UnverifiedVersionPrompt | null;
  detectedVersion?: string | null;
  onConfirm: () => Promise<void>;
  onCancel: () => void;
}

function buildCopy(prompt: UnverifiedVersionPrompt, version: string | null) {
  const { clientName, actionLabel, signatureFailed } = prompt;
  const versionLabel = version ? ` v${version}` : "";
  const title = `检测到 ${clientName} 已更新${versionLabel}`;

  const lead = signatureFailed
    ? `检测到 ${clientName} 已更新为新版本，但官方代码签名核验未通过（可能是官方更换了签发证书，或当前为非官方打包版本）。请确认安装包来源可信后，再将其接纳为本机基线并继续${actionLabel}。`
    : `检测到 ${clientName} 已更新为新版本，但当前安装包未包含可自动核验的官方代码签名。为防止意外覆盖旧版备份，系统默认暂停了自动升级；确认后可将其接纳为本机基线并继续${actionLabel}。`;

  const confirmLabel =
    actionLabel.length <= 2 ? `接纳新版本并继续${actionLabel}` : "接纳新版本并继续";

  const tip =
    "接纳后会把当前版本建档为「本机初始基线」（仅承诺还原到本次操作前状态），原有旧版本备份会完整归档保留，不会被覆盖。";

  return { title, lead, confirmLabel, tip };
}

export function UnverifiedVersionDialog({
  prompt,
  detectedVersion = null,
  onConfirm,
  onCancel,
}: UnverifiedVersionDialogProps) {
  if (!prompt) return null;

  const version = prompt.detectedVersion ?? detectedVersion ?? null;
  const { client, clientName, accepting } = prompt;
  const { title, lead, confirmLabel, tip } = buildCopy(prompt, version);

  return (
    <ClientConfirmation client={client} title={title} lead={lead} tip={tip}
      busy={accepting} confirmLabel={confirmLabel} pendingLabel={`正在建立 ${clientName} 新基线…`}
      onConfirm={onConfirm} onCancel={onCancel}>

      <div className="modal-process-box">
        <span className="modal-process-label">基线变更说明</span>
        <span>
          {version
            ? `当前检测版本：v${version} · 旧版本备份将完整归档保留`
            : `${clientName} 当前版本与旧基线不同 · 旧版本备份将完整归档保留`}
        </span>
      </div>
    </ClientConfirmation>
  );
}
