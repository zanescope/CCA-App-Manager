import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { getBuildFlavor, isTauriRuntime, type BuildFlavor } from "../shared/ipc";

type Snapshot = { flavor: BuildFlavor | null; failed: boolean };
const initial: Snapshot = { flavor: null, failed: false };
const FlavorContext = createContext({ ...initial, retry: () => {} });

export function FlavorProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState(initial);
  const [attempt, setAttempt] = useState(0);
  const request = useRef<Promise<BuildFlavor> | null>(null);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    request.current ??= getBuildFlavor();
    void request.current.then(
      flavor => { if (active) setSnapshot({ flavor, failed: false }); },
      () => { if (active) setSnapshot({ flavor: null, failed: true }); },
    );
    return () => { active = false; };
  }, [attempt]);

  function retry() {
    request.current = null;
    setSnapshot(initial);
    setAttempt(value => value + 1);
  }
  return <FlavorContext.Provider value={{ ...snapshot, retry }}>{children}</FlavorContext.Provider>;
}

export const useFlavor = () => useContext(FlavorContext);
