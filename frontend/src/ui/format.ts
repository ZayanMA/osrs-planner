/** Number formatting shared by the chat, plans and the account panel. */

const full = new Intl.NumberFormat("en-US");

/** 95200000 → "95,200,000". */
export function formatNumber(n: number): string {
  return full.format(n);
}

/**
 * GP the way players write it: 950 → "950", 2900 → "2.9K", 95200000 → "95.2M", 2.1e9 → "2.1B".
 * One decimal, dropped when it's zero.
 */
export function formatGp(n: number): string {
  const sign = n < 0 ? "-" : "";
  const a = Math.abs(n);
  const short = (v: number, unit: string) => `${sign}${(Math.round(v * 10) / 10).toString()}${unit}`;
  if (a >= 1e9) return short(a / 1e9, "B");
  if (a >= 1e6) return short(a / 1e6, "M");
  if (a >= 1e4) return short(a / 1e3, "K");
  return sign + full.format(a);
}

/** XP with separators and a unit: 94213 → "94,213 XP". */
export function formatXp(n: number): string {
  return `${full.format(Math.round(n))} XP`;
}
