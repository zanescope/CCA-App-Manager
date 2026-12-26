import { useEffect, useState } from "react";
import { validateCustomSourceInput, type DownloadSourceProfile } from "./catalogSources";

interface CustomSourceFormProps {
  open: boolean;
  busy: boolean;
  baseSource: DownloadSourceProfile | undefined;
  defaultMode?: "custom-manifest" | "mirror-proxy";
  onSave: (profile: DownloadSourceProfile) => void;
  onCancel: () => void;
}

export function CustomSourceForm({
  open,
  busy,
  baseSource,
  defaultMode = "custom-manifest",
  onSave,
  onCancel,
}: CustomSourceFormProps) {
  const [customMode, setCustomMode] = useState<"custom-manifest" | "mirror-proxy">(defaultMode);
  const [customLabel, setCustomLabel] = useState("");
  const [customUrl, setCustomUrl] = useState("");
  const [customSha, setCustomSha] = useState("");
  const [customError, setCustomError] = useState<string | null>(null);

  // Preserve the draft when collapsed, but never render private inputs while masked.
  useEffect(() => {
    if (!open) setCustomError(null);
  }, [open]);
  if (!open) return null;

  function resetDraft() {
    setCustomLabel("");
    setCustomUrl("");
    setCustomSha("");
    setCustomError(null);
  }

  function handleSave() {
    if (!baseSource || busy) return;
    const result = validateCustomSourceInput({
      label: customLabel,
      mode: customMode,
      url: customUrl,
      sha256: customSha,
      baseManifestUrl: baseSource.manifestUrl,
      baseManifestSha256: baseSource.expectedManifestSha256,
    });
    if (!result.ok) {
      setCustomError(result.error);
      return;
    }
    onSave(result.profile);
    resetDraft();
  }

  return (
    <div className="catalog-add-box" role="region" aria-label="添加自定义下载源">
      <div className="row-between">
        <strong className="extension-title">添加自定义下载源</strong>
        <div className="seg" role="group" aria-label="自定义源类型">
          <button
            type="button"
            className={customMode === "custom-manifest" ? "active" : ""}
            onClick={() => {
              setCustomMode("custom-manifest");
              setCustomError(null);
            }}
          >
            独立镜像站 / 清单
          </button>
          <button
            type="button"
            className={customMode === "mirror-proxy" ? "active" : ""}
            onClick={() => {
              setCustomMode("mirror-proxy");
              setCustomError(null);
            }}
          >
            GitHub 代理前缀
          </button>
        </div>
      </div>

      <div className="form-grid mb-0">
        <label className="field">
          来源名称
          <input
            value={customLabel}
            onChange={(e) => {
              setCustomLabel(e.target.value);
              setCustomError(null);
            }}
            placeholder={customMode === "custom-manifest" ? "例如：自建镜像站" : "例如：GitHub 加速代理"}
          />
        </label>
        <label className="field">
          {customMode === "custom-manifest" ? "镜像站 HTTPS 地址或清单 URL" : "GitHub 代理 HTTPS 前缀"}
          <input
            type="url"
            value={customUrl}
            onChange={(e) => {
              setCustomUrl(e.target.value);
              setCustomError(null);
            }}
            placeholder={
              customMode === "custom-manifest"
                ? "https://dl.example.cn/catalog.json"
                : "https://proxy.example.cn/"
            }
          />
        </label>
      </div>

      {customMode === "custom-manifest" && (
        <label className="field">
          清单预期 SHA-256（可选）
          <input
            className="mono"
            value={customSha}
            onChange={(e) => {
              setCustomSha(e.target.value);
              setCustomError(null);
            }}
            placeholder="64 位十六进制校验值（可留空）"
          />
        </label>
      )}

      {customError && (
        <div className="banner" data-level="error" role="alert">
          {customError}
        </div>
      )}

      <div className="card-actions mt-0">
        <button type="button" className="btn btn-primary btn-sm" disabled={busy || !baseSource} onClick={handleSave}>
          保存并切换至此源
        </button>
        <button type="button" className="btn btn-sm" onClick={() => {
          resetDraft();
          onCancel();
        }}>
          取消
        </button>
      </div>
    </div>
  );
}
