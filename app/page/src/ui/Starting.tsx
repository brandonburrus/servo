import { useEffect, useState } from "react";
import { Loading } from "./Loading";

/** So long the window stays empty while the app starts, in milliseconds. A start that is over by then shows no logo that only flashes. */
const WAITS = 120;

/** The window until its sessions are read: first nothing at all, and soon Servo's logo. */
export function Starting() {
  const [isLate, setLate] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), WAITS);
    return () => clearTimeout(timer);
  }, []);
  return isLate ? <Loading /> : <div data-tauri-drag-region style={{ position: "absolute", inset: 0 }} />;
}
