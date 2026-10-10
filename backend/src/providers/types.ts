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

/** Progress reported while a reply is being written, for the UI to show live. */
export type ChatEvent =
  | { type: "step"; step: ToolStep }
  | { type: "text"; delta: string }
  /** The model started a new turn; text sent so far was interim and is replaced. */
  | { type: "turn" };

export type Emit = (event: ChatEvent) => void;

export interface Provider {
  id: ProviderId;
  label: string;
  /** Cheap config check so the UI can grey out providers that can't work. */
  status(): Promise<{ ready: boolean; detail: string }>;
  chat(history: ChatTurn[], username: string | undefined, emit: Emit): Promise<ChatResult>;
}
