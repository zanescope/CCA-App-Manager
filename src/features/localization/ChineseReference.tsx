import { useEffect, useId, useMemo, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { getLocalizationTerms, type LocalizationTerm, type PackLocale } from "../../shared/ipc";
import { CLIENT_DISPLAY_NAMES } from "./clientMetadata";
import { useModalFocus } from "../../ui/ModalDialog";

interface Props {
  client: "claude" | "antigravity";
  locale?: PackLocale;
}

const examples = ["Settings", "Projects", "Language", "Sign in", "Open Settings"];

function normalize(value: string) {
  return value.normalize("NFKC").trim().replace(/\s+/g, " ").toLowerCase();
}

// Use only the shipped dictionaries. Neither search text nor clipboard contents
// are part of the IPC. Close the dialog to discard the search and results.
function ReferenceDialog({ client, locale = "zh-CN", onClose, trigger }: Props & {
  onClose: () => void;
  trigger: RefObject<HTMLButtonElement | null>;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const title = useId();
  const [terms, setTerms] = useState<LocalizationTerm[] | null>(null);
  const [query, setQuery] = useState("");
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    let cancelled = false;
    getLocalizationTerms(client, locale).then(
      result => { if (!cancelled) setTerms(result); },
      () => { if (!cancelled) setFailed(true); },
    );
    return () => {
      cancelled = true;
      element.close();
    };
  }, [client, locale]);
  useModalFocus(dialog, { trigger, initialFocusRef: search, onClose });

  const index = useMemo(() => terms?.map(term => ({
    term, en: normalize(term.source), zh: normalize(term.target),
  })) ?? [], [terms]);
  const filter = normalize(query);
  const matches = useMemo(() => {
    if (!filter) return examples.flatMap(text => index.filter(row => row.term.source === text));
    const rank = (a: string, b: string) =>
      a === filter || b === filter ? 0 : a.startsWith(filter) || b.startsWith(filter) ? 1 : 2;
    return index.filter(row => row.en.includes(filter) || row.zh.includes(filter))
      .sort((a, b) => rank(a.en, a.zh) - rank(b.en, b.zh) || a.en.length - b.en.length);
  }, [filter, index]);

  return createPortal(
    <dialog ref={dialog} aria-labelledby={title} className="modal-dialog language-reference"
      onCancel={event => { event.preventDefault(); onClose(); }}>
      <div className="modal-header">
        <h2 className="modal-title" id={title}>{CLIENT_DISPLAY_NAMES[client]} 中文对照</h2>
        <button type="button" className="btn btn-sm" onClick={onClose}>关闭</button>
      </div>
      <p className="modal-lead">{client === "antigravity"
        ? "在 Antigravity 打开 Settings → Appearance → Language，选择简体中文或繁體中文。如果没有 Language 选项，可在下方查词。"
        : "当前版本无法安全应用汉化补丁。可在下方查找 Claude 的菜单、按钮和设置，原应用保持不变。"}</p>
      <input ref={search} className="input" type="search" autoComplete="off" spellCheck={false} maxLength={180}
        aria-label="查找界面文字" placeholder="输入界面上的英文或中文" value={query}
        onKeyDown={event => {
          // A native search field can consume Escape before the dialog sees it.
          if (event.key !== "Escape" || event.nativeEvent.isComposing || event.keyCode === 229) return;
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }}
        onChange={event => setQuery(event.currentTarget.value)} />
      <div role="status" className="language-reference-status">
        {failed ? "内置词库加载失败，请关闭后重试。" : !terms ? "正在读取内置词库…" :
          !filter ? "常用词条" : !matches.length ? "未找到对应词条，请试试较短的关键词。" :
          matches.length > 30 ? "仅显示前 30 条，请缩小查找范围。" : "找到 " + matches.length + " 条"}
      </div>
      <dl key={filter} className="language-reference-list">
        {matches.slice(0,30).map(({ term }, i) => (
          <div key={i}><dt lang="en">{term.source}</dt><dd lang={locale}>{term.target}</dd></div>
        ))}
      </dl>
    </dialog>, trigger.current?.closest(".app-shell") ?? document.body,
  );
}

export function ChineseReference({ client, locale, className }: Props & { className: string }) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return <>
    <button ref={trigger} type="button" className={className} aria-haspopup="dialog" onClick={() => setOpen(true)}>
      {client === "antigravity" ? "中文设置" : "中文对照"}
    </button>
    {open && <ReferenceDialog key={client + locale} client={client} locale={locale} trigger={trigger} onClose={() => setOpen(false)} />}
  </>;
}
