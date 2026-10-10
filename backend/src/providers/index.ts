import type { ProviderId } from "../config.js";
import { anthropicApiProvider } from "./anthropicApi.js";
import { claudeCodeProvider } from "./claudeCode.js";
import { ollamaProvider } from "./ollama.js";
import type { Provider } from "./types.js";

export const providers: Record<ProviderId, Provider> = {
  "claude-code": claudeCodeProvider,
  "anthropic-api": anthropicApiProvider,
  ollama: ollamaProvider,
};
