import { createContext, useCallback, useContext, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { RunningProcessDialog, type RunningProcessDialogProps } from "../features/localization/RunningProcessDialog";

type Request = RunningProcessDialogProps;
type Register = (request: Request) => () => void;
const Registration = createContext<Register | null>(null);

/** One visible confirmation across both layouts, including embedded panels.
 * The originating workflow owns its retry, cancellation and freshness checks. */
export function ProcessCloseController({ children }: { children: ReactNode }) {
  const [queue, setQueue] = useState<{ id: number; request: Request }[]>([]);
  const sequence = useRef(0);
  const register = useCallback((request: Request) => {
    const entry = { id: ++sequence.current, request };
    setQueue(items => [...items, entry]);
    return () => setQueue(items => items.filter(item => item !== entry));
  }, []);
  const current = queue[0];
  return (
    <Registration.Provider value={register}>
      {children}
      {current && <RunningProcessDialog key={current.id} {...current.request} />}
    </Registration.Provider>
  );
}

export function ProcessCloseSource(props: RunningProcessDialogProps) {
  const register = useContext(Registration);
  const latest = useRef(props);
  latest.current = props;
  const { prompt } = props;
  useLayoutEffect(() => {
    if (!register || !prompt) return;
    let answered = false;
    const take = () => {
      if (answered || prompt.closing || latest.current.prompt !== prompt) return false;
      answered = true;
      return true;
    };
    const unregister = register({
      prompt,
      onConfirm: async () => { if (take()) await latest.current.onConfirm(); },
      onCancel: () => { if (take()) latest.current.onCancel(); },
    });
    return () => { answered = true; unregister(); };
  }, [register, prompt]);
  // A standalone page still owns exactly one dialog without the application shell.
  return register ? null : <RunningProcessDialog key={JSON.stringify([prompt?.client, prompt?.installRoot])} {...props} />;
}
