import { useEffect, useRef, useState } from "react";
import { setPortalSidebarPrivacy } from "../shared/ipc";

export function useSidebarPrivacy(enabled: boolean, hidden: boolean) {
  const queue = useRef(Promise.resolve());
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    let retry: ReturnType<typeof setTimeout>;
    function sync() {
      // A late acknowledgement of an earlier reveal must finish before sending a hide.
      queue.current = queue.current.then(async () => {
        if (!current) return;
        try {
          await setPortalSidebarPrivacy(hidden);
          if (current) setFailed(false);
        } catch {
          if (current) {
            setFailed(true);
            retry = setTimeout(sync, 2000);
          }
        }
      });
    }
    sync();
    return () => { current = false; clearTimeout(retry); };
  }, [enabled, hidden]);
  return enabled && failed;
}
