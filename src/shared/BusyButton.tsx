import {
  createContext,
  useContext,
  useRef,
  useSyncExternalStore,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";

interface BusyStore {
  isPending: (key: string) => boolean;
  subscribe: (key: string, listener: () => void) => () => void;
  run: (key: string, action: () => Promise<unknown>) => Promise<void>;
}

function createBusyStore(): BusyStore {
  const pending = new Set<string>();
  const listeners = new Map<string, Set<() => void>>();

  function notify(key: string) {
    const set = listeners.get(key);
    if (!set) return;
    for (const listener of set) listener();
  }

  return {
    isPending(key: string) {
      return pending.has(key);
    },
    subscribe(key: string, listener: () => void) {
      let set = listeners.get(key);
      if (!set) {
        set = new Set();
        listeners.set(key, set);
      }
      set.add(listener);
      return () => {
        set?.delete(listener);
        if (set && set.size === 0) {
          listeners.delete(key);
        }
      };
    },
    async run(key: string, action: () => Promise<unknown>) {
      if (pending.has(key)) return;
      pending.add(key);
      notify(key);
      try {
        await action();
      } finally {
        pending.delete(key);
        notify(key);
      }
    },
  };
}

const BusyContext = createContext<BusyStore | null>(null);

export function BusyProvider({ children }: { children: ReactNode }) {
  const storeRef = useRef<BusyStore | null>(null);
  if (!storeRef.current) {
    storeRef.current = createBusyStore();
  }
  return <BusyContext.Provider value={storeRef.current}>{children}</BusyContext.Provider>;
}

export function useOptionalBusyStore(): BusyStore | null {
  return useContext(BusyContext);
}

type Props = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onClick"> & {
  busyKey: string;
  pendingLabel?: ReactNode;
  onAction: () => Promise<unknown>;
};

export function useBusyAction(busyKey: string) {
  const contextStore = useContext(BusyContext);
  const fallbackStoreRef = useRef<BusyStore | null>(null);
  if (!contextStore && !fallbackStoreRef.current) {
    fallbackStoreRef.current = createBusyStore();
  }
  const store = contextStore ?? fallbackStoreRef.current!;

  const pending = useSyncExternalStore(
    (onStoreChange) => store.subscribe(busyKey, onStoreChange),
    () => store.isPending(busyKey),
    () => false,
  );

  return { pending, run: (action: Props["onAction"]) => store.run(busyKey, action) };
}

export function BusyButton({ busyKey, onAction, disabled, children, pendingLabel, ...props }: Props) {
  const { pending, run } = useBusyAction(busyKey);
  return (
    <button
      type="button"
      {...props}
      disabled={disabled || pending}
      aria-busy={pending}
      onClick={() => void run(onAction)}
    >
      {pending && <span className="btn-spinner" aria-hidden="true" />}
      {pending ? pendingLabel ?? children : children}
    </button>
  );
}
