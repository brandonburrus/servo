import { useSyncExternalStore } from "react";
import { hasRoomForPanel } from "../model/room";

const resized = (heard: () => void) => {
  window.addEventListener("resize", heard);
  return () => window.removeEventListener("resize", heard);
};

/** Whether the window has room for the side panel. */
export const useHasRoom = () => useSyncExternalStore(resized, () => hasRoomForPanel(window.innerWidth));
