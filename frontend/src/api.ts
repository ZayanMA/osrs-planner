export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

export interface ProviderInfo { id: ProviderId; label: string; ready: boolean; detail: string }

export interface Player {
  username: string;
  levels: Record<string, number>;
  combatLevel: number;
  totalLevel: number;
  sources: { hiscores: boolean; wikisync: boolean; wikisyncUpdated?: string };
  quests: { completed: string[]; inProgress: string[]; notStarted: string[] } | null;
}

export interface ChatTurn { role: "user" | "assistant"; content: string }
export interface Source { title: string; url: string }
export interface ToolStep { name: string; label: string; detail?: string; sources: Source[]; ok: boolean }
export interface Message extends ChatTurn { steps?: ToolStep[]; error?: boolean; createdAt?: string }
export interface ChatSummary {
  id: string;
  title: string;
  username?: string;
  provider?: ProviderId;
  createdAt: string;
  updatedAt: string;
}
export interface Chat extends ChatSummary { messages: Message[] }

export interface ModelOption { id: string; label: string }
export interface ModelSettings { claudeCodeModel: string; anthropicModel: string }
export interface Settings extends ModelSettings {
  options: { claudeCode: ModelOption[]; anthropic: ModelOption[] };
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init);
  const body = res.status === 204 ? {} : await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(body.error ?? `Request failed (${res.status})`);
  return body as T;
}

export const api = {
  providers: () => request<{ default: ProviderId; providers: ProviderInfo[] }>("/api/providers"),
  settings: () => request<Settings>("/api/settings"),
  updateSettings: (patch: Partial<ModelSettings>) => request<Settings>("/api/settings", json("PATCH", patch)),
  player: (name: string) => request<Player>(`/api/player/${encodeURIComponent(name)}`),
  chats: () => request<ChatSummary[]>("/api/chats"),
  chat: (id: string) => request<Chat>(`/api/chats/${id}`),
  createChat: (username?: string) => request<Chat>("/api/chats", json("POST", { username })),
  renameChat: (id: string, title: string) => request<Chat>(`/api/chats/${id}`, json("PATCH", { title })),
  deleteChat: (id: string) => request<unknown>(`/api/chats/${id}`, { method: "DELETE" }),
  send: (id: string, provider: ProviderId, content: string, username?: string) =>
    request<Chat>(`/api/chats/${id}/messages`, json("POST", { provider, content, username })),
};

function json(method: string, body: unknown): RequestInit {
  return { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
}
