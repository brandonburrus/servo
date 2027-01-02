import { useEffect, useState } from "react";
import { type Bytes, whole } from "../model/bytes";
import { Problem } from "../model/server";

/** What is read of a file, from the moment that somebody looks at it. What was there stays until the next state of it is. */
export function useRead<It>(file: unknown, read: (isOver: () => boolean) => Promise<It | null>): { it: It | null; problem: Problem | null } {
  const [now, set] = useState<{ it: It | null; problem: Problem | null }>({ it: null, problem: null });
  useEffect(() => {
    let isOver = false;
    read(() => isOver).then(
      (it) => !isOver && it !== null && set({ it, problem: null }),
      (error: unknown) => !isOver && set({ it: null, problem: Problem.of(error) }),
    );
    return () => {
      isOver = true;
    };
  }, [file]);
  return now;
}

/** An address of the whole file for what plays or shows it, which is there only as long as that. */
export function useUrl(bytes: Bytes, type: string): { url: string | null; blob: Blob | null; part: number; problem: Problem | null } {
  const [part, setPart] = useState(0);
  const { it, problem } = useRead(bytes, async (isOver) => {
    const all = await whole(bytes, isOver, (part) => !isOver() && setPart(part));
    return all && new Blob([all], { type });
  });
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!it) return setUrl(null);
    const own = URL.createObjectURL(it);
    setUrl(own);
    return () => URL.revokeObjectURL(own);
  }, [it]);
  return { url, blob: it, part, problem };
}
