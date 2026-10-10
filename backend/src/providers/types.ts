import type { ProviderId } from "../config.js";

export interface ChatTurn {
  role: "user" | "assistant";
  content: string;
}

export interface ToolCallLog {
  name: string;
  input: unknown;
  ok: boolean;
}

export interface ChatResult {
  reply: string;
  toolCalls: ToolCallLog[];
}

export interface Provider {
  id: ProviderId;
  label: string;
  /** Cheap config check so the UI can grey out providers that can't work. */
  status(): Promise<{ ready: boolean; detail: string }>;
  chat(history: ChatTurn[], username?: string): Promise<ChatResult>;
}
