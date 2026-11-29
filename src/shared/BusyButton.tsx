import { createContext, useContext, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";

function useBusyKeys() {
  const pending = useRef(new Set<string>());
  const [keys, setKeys] = useState<ReadonlySet<string>>(() => new Set());
  async function run(key: string, action: () => Promise<unknown>) {
    if (pending.current.has(key)) return;
    pending.current.add(key);
    setKeys(new Set(pending.current));
    try {
      await action();
    } finally {
      pending.current.delete(key);
      setKeys(new Set(pending.current));
    }
  }
  return { keys, run };
}

const BusyContext = createContext<ReturnType<typeof useBusyKeys> | null>(null);

export function BusyProvider({ children }: { children: ReactNode }) {
  const busy = useBusyKeys();
  return <BusyContext.Provider value={busy}>{children}</BusyContext.Provider>;
}

type Props = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onClick"> & {
  busyKey: string;
  onAction: () => Promise<unknown>;
};

export function BusyButton({ busyKey, onAction, disabled, ...props }: Props) {
  const local = useBusyKeys();
  const busy = useContext(BusyContext) ?? local;
  const pending = busy.keys.has(busyKey);
  return <button type="button" {...props} disabled={disabled || pending} aria-busy={pending}
    onClick={() => void busy.run(busyKey, onAction)} />;
}

