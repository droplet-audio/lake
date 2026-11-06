import { useEffect, useRef } from "react";
import type { Unlisten } from "../api/types";

type Subscribe<T> = (cb: (payload: T) => void) => Promise<Unlisten>;

/**
 * Subscribes to a host event for the component's lifetime. The handler is read
 * through a ref so callers can pass a fresh closure every render.
 */
export function useEvent<T>(subscribe: Subscribe<T> | null, handler: (payload: T) => void): void {
  const ref = useRef(handler);
  useEffect(() => {
    ref.current = handler;
  });
  useEffect(() => {
    if (!subscribe) return;
    const sub: { unlisten?: Unlisten; dead: boolean } = { dead: false };
    subscribe((p) => ref.current(p)).then((u) => {
      if (sub.dead) u();
      else sub.unlisten = u;
    });
    return () => {
      sub.dead = true;
      sub.unlisten?.();
    };
  }, [subscribe]);
}
