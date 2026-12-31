import chromium from "./chromium.json";

/** From then on its age is shown: Chromium's own fixes come about every two weeks. */
const OLD = 14;

/** The Chromium in this app, whose date is the day that it was released on. */
export const CHROMIUM = {
  major: chromium.major,
  from: new Date(`${chromium.from}T12:00:00`),
};

/** How many days ago it was released. */
export const daysOld = (now = Date.now()) => Math.max(0, Math.round((now - CHROMIUM.from.getTime()) / 86_400_000));
export const isOld = (now = Date.now()) => daysOld(now) >= OLD;
