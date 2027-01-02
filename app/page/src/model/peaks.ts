/** A longer sound is not drawn, because all of it has to be in memory for that. */
export const LONGEST = 30 * 60;
const COUNT = 160;
const RATE = 8000;

/** How loud a sound is along its way, each from 0 to 1. Nothing when it can't be told. */
export async function peaksOf(file: Blob): Promise<number[] | null> {
  try {
    const sound = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(await file.arrayBuffer());
    const all = Array.from({ length: sound.numberOfChannels }, (_, n) => sound.getChannelData(n));
    const step = sound.length / COUNT;
    const peaks = Array.from({ length: COUNT }, (_, n) => {
      let sum = 0;
      const [from, to] = [Math.floor(n * step), Math.max(Math.floor(n * step) + 1, Math.floor((n + 1) * step))];
      for (const one of all) for (let at = from; at < to; at += 1) sum += (one[at] ?? 0) ** 2;
      return Math.sqrt(sum / ((to - from) * all.length));
    });
    const most = Math.max(...peaks);
    return most > 0 ? peaks.map((it) => it / most) : peaks;
  } catch {
    return null;
  }
}
