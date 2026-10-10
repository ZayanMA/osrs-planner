import { z } from "zod";
import { config } from "../config.js";
import { systemPrompt } from "../prompt.js";
import { runTool, tools } from "../tools.js";
import type { Provider, ToolCallLog } from "./types.js";

/**
 * Local models through Ollama's native /api/chat endpoint. Use a model with
 * tool-calling support (e.g. qwen3, llama3.1+); small models follow the
 * "read the wiki first" instructions less reliably than Claude does.
 */

const MAX_ITERATIONS = 12;

interface OllamaMessage {
  role: "system" | "user" | "assistant" | "tool";
  content: string;
  tool_calls?: { function: { name: string; arguments: Record<string, unknown> } }[];
  tool_name?: string;
}

const ollamaTools = tools.map((t) => ({
  type: "function",
  function: { name: t.name, description: t.description, parameters: z.toJSONSchema(t.schema) },
}));

async function post<T>(path: string, body?: unknown): Promise<T> {
  const res = await fetch(`${config.ollama.url}${path}`, {
    method: body ? "POST" : "GET",
    headers: { "Content-Type": "application/json" },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error(`Ollama returned HTTP ${res.status}: ${await res.text()}`);
  return (await res.json()) as T;
}

export const ollamaProvider: Provider = {
  id: "ollama",
  label: "Local model (Ollama)",

  async status() {
    try {
      const { models } = await post<{ models: { name: string }[] }>("/api/tags");
      const found = models.some((m) => m.name === config.ollama.model || m.name === `${config.ollama.model}:latest`);
      return found
        ? { ready: true, detail: `Ollama model ${config.ollama.model}.` }
        : { ready: false, detail: `Ollama is running but "${config.ollama.model}" isn't pulled (ollama pull ${config.ollama.model}).` };
    } catch {
      return { ready: false, detail: `Ollama not reachable at ${config.ollama.url}.` };
    }
  },

  async chat(history, username) {
    const messages: OllamaMessage[] = [{ role: "system", content: systemPrompt(username) }, ...history];
    const toolCalls: ToolCallLog[] = [];

    for (let i = 0; i < MAX_ITERATIONS; i++) {
      const { message } = await post<{ message: OllamaMessage }>("/api/chat", {
        model: config.ollama.model,
        messages,
        tools: ollamaTools,
        stream: false,
      });
      messages.push(message);

      if (!message.tool_calls?.length) return { reply: message.content.trim(), toolCalls };

      for (const call of message.tool_calls) {
        const result = await runTool(call.function.name, call.function.arguments);
        toolCalls.push({ name: call.function.name, input: call.function.arguments, ok: result.ok });
        messages.push({ role: "tool", tool_name: call.function.name, content: result.output });
      }
    }

    throw new Error(`Stopped after ${MAX_ITERATIONS} tool rounds without a final answer.`);
  },
};
