import { useState } from "react";
import { ModalDialog } from "../../ui/ModalDialog";
import { CLIENT_DISPLAY_NAMES } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

type Props = { actions: LocalizationController; privacyMode: boolean };

export function MissingPackDialog({ actions, privacyMode }: Props) {
  const prompt = actions.missingPackPrompt;
  if (!prompt) return null;
  // Reset the directory whenever the target changes or privacy is enabled.
  return <ReplacementForm key={JSON.stringify([prompt.client, prompt.asarPath, privacyMode])}
    actions={actions} privacyMode={privacyMode} clientName={CLIENT_DISPLAY_NAMES[prompt.client]} />;
}

function ReplacementForm({ actions, privacyMode, clientName }: Props & { clientName: string }) {
  const [directory, setDirectory] = useState("");
  return (
    <ModalDialog title={`${clientName} 需要重新选择词库`}
      onClose={actions.dismissMissingPackPrompt}
      actions={<>
        <button type="button" className="btn" onClick={actions.dismissMissingPackPrompt}>取消</button>
        <button type="button" className="btn"
          onClick={() => void actions.chooseReplacementPack(null)}>切换为内置词库</button>
        <button type="button" className="btn btn-primary" disabled={privacyMode || !directory.trim()}
          onClick={() => void actions.chooseReplacementPack(directory)}>应用自定义词库</button>
      </>}>
      <p className="modal-lead">原自定义词库的本地快照不可用。请先重新汉化，再继续原操作。取消会保留当前配置。</p>
      <label className="field">
        重新选择自定义词库目录
        <input className="input" type="text" autoComplete="off" spellCheck={false}
          disabled={privacyMode} value={directory}
          placeholder={privacyMode ? "关闭隐私遮罩后可填写目录" : "粘贴包含词库清单的文件夹路径"}
          onChange={event => setDirectory(event.target.value)} />
      </label>
    </ModalDialog>
  );
}
