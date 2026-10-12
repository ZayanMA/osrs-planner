import type { ProviderId } from "../config.js";
import type { ToolContext, ToolStep } from "../tools.js";

export interface ChatTurn {
  role: "user" | "assistant";
  content: string;
}

export interface ChatResult {
  reply: string;
  /** Every tool call made while answering, in order. */
  steps: ToolStep[];
  /** The provider's own session for this chat, if it keeps one; passed back with the next message. */
  session?: string;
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
  /**
   * session is what this provider returned last time, when every earlier message in history went
   * through it; a provider that keeps one can then send just the new message.
   */
  chat(history: ChatTurn[], context: ToolContext, emit: Emit, session?: string): Promise<ChatResult>;
  /** Deletes a session chat() returned, once its chat is deleted or it has been replaced. */
  forgetSession?(session: string): Promise<void>;
}
