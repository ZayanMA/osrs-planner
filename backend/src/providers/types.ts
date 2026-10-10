import type { ProviderId } from "../config.js";
import type { ToolStep } from "../tools.js";

export interface ChatTurn {
  role: "user" | "assistant";
  content: string;
}

export interface ChatResult {
  reply: string;
  /** Every tool call made while answering, in order. */
  steps: ToolStep[];
}

export interface Provider {
  id: ProviderId;
  label: string;
  /** Cheap config check so the UI can grey out providers that can't work. */
  status(): Promise<{ ready: boolean; detail: string }>;
  chat(history: ChatTurn[], username?: string): Promise<ChatResult>;
}
