import { useSyncExternalStore } from "react";

/** Something that views follow. What changes in one frame is told once. */
export class Store {
  version = 0;
  private listeners = new Set<() => void>();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  protected changed() {
    this.version += 1;
    for (const listener of this.listeners) listener();
  }
}

export function useStore<T extends Store>(store: T): T {
  useSyncExternalStore(store.subscribe, () => store.version);
  return store;
}
