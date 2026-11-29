import { useEffect, useRef, useState } from "react";
import { getPrivacyMode, setPrivacyMode } from "../shared/ipc";

type Request = { write: boolean | null };
type Outcome = { request: Request; hidden: boolean | null };

export function usePrivacyMode() {
  const [request, setRequest] = useState<Request>({ write: null });
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const queue = useRef(Promise.resolve());

  useEffect(() => {
    let active = true;
    let retry: ReturnType<typeof setTimeout>;
    function run() {
      // A retry already in flight must finish before an explicit repair is applied.
      queue.current = queue.current.then(async () => {
        if (!active) return;
        try {
          let hidden = request.write;
          if (hidden === null) {
            hidden = await getPrivacyMode();
            if (typeof hidden !== "boolean") throw new Error("Invalid privacy preference");
          } else {
            await setPrivacyMode(hidden);
          }
          if (active) setOutcome({ request, hidden });
        } catch {
          if (!active) return;
          setOutcome({ request, hidden: null });
          // Retry reads and hides. Revealing after a write failure needs another click.
          if (request.write !== false) retry = setTimeout(run, 2000);
        }
      });
    }
    run();
    return () => { active = false; clearTimeout(retry); };
  }, [request]);

  // A superseded or incomplete operation can never authorize this render to show amounts.
  const result = outcome?.request === request ? outcome : null;
  const hidden = result?.hidden !== false;
  if (result?.hidden === null) {
    const label = request.write === false ? "重试关闭隐私模式" : "保存为开启";
    return {
      hidden, disabled: false, label,
      notice: request.write === null ? "无法读取隐私设置，当前已隐藏敏感信息。" : "隐私设置尚未保存，当前已隐藏敏感信息。",
      onClick: () => setRequest({ write: request.write ?? true }),
    };
  }
  if (!result) {
    return {
      hidden, disabled: true, notice: null,
      label: request.write === null ? "正在读取隐私设置…" : "正在保存隐私设置…",
      onClick: () => {},
    };
  }
  return {
    hidden, disabled: false, notice: null,
    label: hidden ? "隐私模式：已开启" : "隐私模式：已关闭",
    onClick: () => setRequest({ write: !hidden }),
  };
}
