/** When a line of a crontab runs, in words. */
const MACROS: Record<string, string> = {
  "@reboot": "When the computer starts", "@yearly": "On January 1 at 00:00", "@annually": "On January 1 at 00:00", "@monthly": "On day 1 of the month at 00:00", "@weekly": "On Sundays at 00:00",
  "@daily": "Every day at 00:00", "@midnight": "Every day at 00:00", "@hourly": "Every hour",
};
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const two = (n: number) => String(n).padStart(2, "0");
const listed = (all: string[]) => (all.length < 2 ? all.join("") : `${all.slice(0, -1).join(", ")} and ${all.at(-1)}`);

/** The single numbers of a field, or nothing when it has steps or ranges. */
function numbersIn(text: string, least: number, most: number, names: string[] = [], from = 0): number[] | null {
  const all = text.split(",").map((it) => {
    const at = names.findIndex((name) => name.slice(0, 3).toLowerCase() === it.toLowerCase());
    return at >= 0 ? at + from : /^\d+$/.test(it) ? Number(it) : NaN;
  });
  return all.every((it) => it >= least && it <= most) ? all : null;
}
const spanIn = (text: string, least: number, most: number, names: string[] = [], from = 0): [number, number] | null => {
  const [first, last, ...rest] = text.split("-");
  const all = last && !rest.length ? [numbersIn(first!, least, most, names, from), numbersIn(last, least, most, names, from)] : [];
  return all[0]?.length === 1 && all[1]?.length === 1 && all[0][0]! <= all[1][0]! ? [all[0][0]!, all[1][0]!] : null;
};
/** The step of a field. One that doesn't go into the whole, such as 45 minutes, ends early each time, so it is none. */
const stepIn = (text: string, whole: number) => {
  const step = Number(/^\*\/(\d{1,2})$/.exec(text)?.[1] ?? 0);
  return step && step < whole && whole % step === 0 ? step : null;
};

export function runsWhen(line: string): string | null {
  const text = line.trim();
  const macro = /^@\w+/.exec(text)?.[0].toLowerCase();
  if (macro) return MACROS[macro] ?? null;
  const fields = /^([\d*/,-]+)\s+([\d*/,-]+)\s+([\d*/,-]+)\s+([\w*/,-]+)\s+([\w*/,-]+)\s+(\S+)/.exec(text)?.slice(1);
  // Six fields of times are another kind of cron, which begins with seconds.
  if (!fields || /^[\d*/,?-]+$/.test(fields[5]!)) return null;
  const [minute, hour, day, month, weekday] = fields as [string, string, string, string, string];
  const [minutes, hours] = [numbersIn(minute, 0, 59), numbersIn(hour, 0, 23)];
  const [perMinutes, perHours, span] = [stepIn(minute, 60), stepIn(hour, 24), spanIn(hour, 0, 23)];
  const isEach = minute === "*" || perMinutes === 1;
  const often = isEach ? "Every minute" : perMinutes ? `Every ${perMinutes} minutes` : null;
  let time: string;
  if (minutes && hours && minutes.length * hours.length <= 4) time = `at ${listed(hours.flatMap((h) => minutes.map((m) => `${two(h)}:${two(m)}`)))}`;
  else if (often && (hour === "*" || span || hours)) time = hour === "*" ? often : `${often}, ${span ? `from ${two(span[0])}:00 to ${two(span[1])}:59` : `in the hour${hours!.length > 1 ? "s" : ""} from ${listed(hours!.map((h) => `${two(h)}:00`))}`}`;
  else if (minutes?.length === 1 && (hour === "*" || perHours || span)) {
    const past = minutes[0] ? `, ${minutes[0]} minute${minutes[0] > 1 ? "s" : ""} past` : "";
    time = `${perHours && perHours > 1 ? `Every ${perHours} hours` : "Every hour"}${past}${span ? `, from ${two(span[0])}:${two(minutes[0]!)} to ${two(span[1])}:${two(minutes[0]!)}` : ""}`;
  } else return null;

  const on: string[] = [];
  const weekdays = weekday === "*" ? null : weekday === "1-5" || /^mon-fri$/i.test(weekday) ? "on weekdays" : /^(?:0,6|6,0|6,7|sat,sun|sun,sat)$/i.test(weekday) ? "on weekends" : undefined;
  const named = (n: number) => DAYS[n % 7]!;
  if (weekdays) on.push(weekdays);
  else if (weekdays === undefined) {
    const [all, range] = [numbersIn(weekday, 0, 7, DAYS), spanIn(weekday, 0, 7, DAYS)];
    if (!all && !range) return null;
    on.push(all ? `on ${listed(all.map((it) => `${named(it)}s`))}` : `from ${named(range![0])} to ${named(range![1])}`);
  }
  const [inMonths, monthSpan] = [numbersIn(month, 1, 12, MONTHS, 1), spanIn(month, 1, 12, MONTHS, 1)];
  const nameOf = (n: number) => MONTHS[n - 1]!;
  // Then the month is that of both, which takes more words than it helps.
  if (month !== "*" && day !== "*" && weekday !== "*") return null;
  if (month !== "*" && !inMonths && !monthSpan) return null;
  if (day !== "*") {
    const [all, range] = [numbersIn(day, 1, 31), spanIn(day, 1, 31)];
    if (!all && !range) return null;
    const said = all ? `on day${all.length > 1 ? "s" : ""} ${listed(all.map(String))}` : `on days ${range![0]} to ${range![1]}`;
    // With both, cron takes a day that is either.
    on.unshift(`${said} of ${month === "*" ? "the month" : inMonths ? listed(inMonths.map(nameOf)) : `each month from ${nameOf(monthSpan![0])} to ${nameOf(monthSpan![1])}`}`);
  } else if (month !== "*") on.push(inMonths ? `in ${listed(inMonths.map(nameOf))}` : `from ${nameOf(monthSpan![0])} to ${nameOf(monthSpan![1])}`);
  const days = day !== "*" && weekday !== "*" ? on.join(" or ") : on.join(" ");
  const all = time.startsWith("at ") ? `${days || "every day"} ${time}` : days ? `${time}, ${days}` : time;
  return all.slice(0, 1).toUpperCase() + all.slice(1);
}
