import { cached, getJson, HOUR, MINUTE } from "./http.js";

const API = "https://prices.runescape.wiki/api/v1/osrs";

interface MappingItem { id: number; name: string; members: boolean; limit?: number; highalch?: number; value: number }

const getMapping = cached(24 * HOUR, () => getJson<MappingItem[]>(`${API}/mapping`));
const getLatest = cached(MINUTE, () =>
  getJson<{ data: Record<string, { high: number | null; low: number | null }> }>(`${API}/latest`),
);
const getHourly = cached(5 * MINUTE, () =>
  getJson<{ data: Record<string, { highPriceVolume: number; lowPriceVolume: number }> }>(`${API}/1h`),
);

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
    url: `https://prices.runescape.wiki/osrs/item/${item.id}`,
    members: item.members,
    instantBuy: price?.high ?? null,
    instantSell: price?.low ?? null,
    tradedLastHour: vol ? vol.highPriceVolume + vol.lowPriceVolume : 0,
    geBuyLimitPer4h: item.limit ?? null,
    highAlch: item.highalch ?? null,
  };
}
