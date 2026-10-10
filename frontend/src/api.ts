export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

export interface ProviderInfo { id: ProviderId; label: string; ready: boolean; detail: string }

export interface Player {
  username: string;
  levels: Record<string, number>;
  combatLevel: number;
  totalLevel: number;
  sources: { hiscores: boolean; wikisync: boolean; wikisyncUpdated?: string };
  quests: { completed: string[]; inProgress: string[] } | null;
}

export interface ChatTurn { role: "user" | "assistant"; content: string }
export interface ToolCall { name: string; input: unknown; ok: boolean }
export interface ChatResult { reply: string; toolCalls: ToolCall[] }

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init);
  const body = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(body.error ?? `Request failed (${res.status})`);
  return body as T;
}

export const api = {
  providers: () => request<{ default: ProviderId; providers: ProviderInfo[] }>("/api/providers"),
  player: (name: string) => request<Player>(`/api/player/${encodeURIComponent(name)}`),
  chat: (provider: ProviderId, history: ChatTurn[], username?: string) =>
    request<ChatResult>("/api/chat", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ provider, history, username }),
    }),
};
