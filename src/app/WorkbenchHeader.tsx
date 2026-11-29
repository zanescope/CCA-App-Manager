import { useFlavor } from "./FlavorContext";
import { BusyButton } from "../shared/BusyButton";

interface WorkbenchHeaderProps {
  privacy: { hidden: boolean; label: string; disabled: boolean; onClick: () => void };
  scanning: boolean;
  onRescan: () => Promise<void>;
}

export function WorkbenchHeader({ privacy, scanning, onRescan }: WorkbenchHeaderProps) {
  const branding = useFlavor().flavor?.branding;
  return (
    <header className="topbar">
      <div>
        <h1 className="brand-title">
          {branding?.logoDataUrl && <img className="brand-logo" src={branding.logoDataUrl} alt="" />}
          {branding?.appName ?? "CCA-App-Manager"}
          <span className="license-pill">{branding?.badgeText ?? "AGPL-3.0-only · 开源可审计"}</span>
        </h1>
        <p className="brand-sub">
          {branding?.subtitle ?? "Codex、Claude 与 Antigravity 桌面端统一管理工具：支持安装、汉化、接口配置与模型核验（无遥测上报，所有文件改动均留存 SHA-256 记录）"}
        </p>
      </div>
      <div className="topbar-actions">
        <button
          className={`btn ${privacy.hidden ? "btn-privacy-on" : ""}`}
          disabled={privacy.disabled}
          onClick={privacy.onClick}
        >
          {privacy.label}
        </button>
        <BusyButton className="btn btn-primary" busyKey="manual-scan" onAction={onRescan} disabled={scanning}>
          {scanning ? "正在扫描…" : "重新扫描本机"}
        </BusyButton>
      </div>
    </header>
  );
}
