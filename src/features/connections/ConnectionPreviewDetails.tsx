import type { SwitchPreview } from "../../shared/ipc/generated";

export const slotNames = { Official: "官方订阅", Provider: "第三方 API" };
const actions = { Create: "新建", Update: "修改", Remove: "删除" };

export function ConnectionPreviewDetails({
  clientName,
  preview,
  privacyMode,
  hideExitTip = false,
  useOriginalConfigLabel = false,
}: {
  clientName: string;
  preview: SwitchPreview;
  privacyMode: boolean;
  hideExitTip?: boolean;
  useOriginalConfigLabel?: boolean;
}) {
  const names = useOriginalConfigLabel ? { Official: "原有配置", Provider: "网关配置" } : slotNames;
  return (
    <>
      <div>
        {clientName} · {names[preview.from]} → {names[preview.to]}
      </div>
      {preview.providerHost && <div>目标主机　{privacyMode ? "已隐藏" : preview.providerHost}</div>}
      {preview.files.length > 0 ? (
        <div className="table-wrap">
          <table className="audit-table">
            <thead>
              <tr>
                <th>文件</th>
                <th>变更</th>
                <th>影响字段</th>
              </tr>
            </thead>
            <tbody>
              {preview.files.map(([file, action]) => (
                <tr key={file}>
                  <td className="mono">{file}</td>
                  <td>{actions[action]}</td>
                  <td className="mono">
                    {preview.fields
                      .filter((change) => change.file === file)
                      .map((change) => change.field)
                      .join("、") || "—"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p className="inline-tip m-0">配置文件无需改动。</p>
      )}
      {preview.synchronizeHistory && (
        <div>
          {preview.to === "Official"
            ? `将同步本机 Codex 会话与归档历史到${names.Official}，包括使用网关期间新建的会话。`
            : `将同步本机 Codex 会话与归档历史至网关线路，之后可全部迁回${names.Official}。`}
        </div>
      )}
      {!hideExitTip && <p className="inline-tip m-0">请先退出目标客户端后再确认。</p>}
    </>
  );
}
