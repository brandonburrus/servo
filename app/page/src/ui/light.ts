import { useSyncExternalStore } from "react";

const light = matchMedia("(prefers-color-scheme:light)");
export const useLight = () =>
  useSyncExternalStore((heard) => {
    light.addEventListener("change", heard);
    return () => light.removeEventListener("change", heard);
  }, () => light.matches);
