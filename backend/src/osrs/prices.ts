import { config } from "../config.js";
import { cached, getJson, HOUR, MINUTE } from "./http.js";

const API = `${config.externalApis.pricesBaseUrl}/api/v1/osrs`;

interface MappingItem { id: number; name: string; members: boolean; limit?: number; highalch?: number; value: number }

const getMapping = cached(24 * HOUR, () => getJson<MappingItem[]>(`${API}/mapping`));
const getLatest = cached(MINUTE, () =>
  getJson<{ data: Record<string, { high: number | null; low: number | null }> }>(`${API}/latest`),
);
const getHourly = cached(5 * MINUTE, () =>
  getJson<{ data: Record<string, { highPriceVolume: number; lowPriceVolume: number }> }>(`${API}/1h`),
);

/** Each item's current GE price (the instant-buy price, else instant-sell) by exact name, ignoring case; items the GE doesn't trade are left out. */
export async function pricesByName(names: string[]): Promise<Map<string, { name: string; id: number; price: number }>> {
  const [mapping, latest] = await Promise.all([getMapping(), getLatest()]);
  const byName = new Map(mapping.map((m) => [m.name.toLowerCase(), m]));
  const out = new Map<string, { name: string; id: number; price: number }>();
  for (const name of names) {
    const item = byName.get(name.toLowerCase());
    const p = item && latest.data[item.id];
    const price = p ? p.high ?? p.low : null;
    if (item && price !== null && price !== undefined) out.set(name.toLowerCase(), { name: item.name, id: item.id, price });
  }
  return out;
}

export async function lookupPrice(itemName: string) {
  const mapping = await getMapping();
  const q = itemName.trim().toLowerCase();
  const item =
    mapping.find((m) => m.name.toLowerCase() === q) ??
    mapping.find((m) => m.name.toLowerCase().startsWith(q)) ??
    mapping.find((m) => m.name.toLowerCase().includes(q));
  if (!item) return null;

  const [latest, hourly] = await Promise.all([getLatest(), getHourly()]);
  const price = latest.data[item.id];
  const vol = hourly.data[item.id];
  return {
    id: item.id,
    name: item.name,
    url: `${config.externalApis.pricesBaseUrl}/osrs/item/${item.id}`,
    members: item.members,
    instantBuy: price?.high ?? null,
    instantSell: price?.low ?? null,
    tradedLastHour: vol ? vol.highPriceVolume + vol.lowPriceVolume : 0,
    geBuyLimitPer4h: item.limit ?? null,
    highAlch: item.highalch ?? null,
  };
}
