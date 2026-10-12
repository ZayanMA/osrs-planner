import { z } from "zod";
import { config } from "../config.js";
import { systemPrompt } from "../prompt.js";
import { activeTools, runTool, type ToolStep } from "../tools.js";
import type { Emit, Provider } from "./types.js";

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

const ollamaTools = () => activeTools().map((t) => ({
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

/** Streams one /api/chat reply, passing text along as it arrives, and returns the whole message. */
async function streamChat(messages: OllamaMessage[], emit: Emit): Promise<OllamaMessage> {
  const res = await fetch(`${config.ollama.url}/api/chat`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ model: config.ollama.model, messages, tools: ollamaTools(), stream: true }),
  });
  if (!res.ok || !res.body) throw new Error(`Ollama returned HTTP ${res.status}: ${await res.text()}`);

  const reply: OllamaMessage = { role: "assistant", content: "" };
  const decoder = new TextDecoder();
  let buffer = "";
  const handle = (line: string) => {
    if (!line.trim()) return;
    const chunk = JSON.parse(line) as { message?: OllamaMessage; error?: string };
    if (chunk.error) throw new Error(`Ollama: ${chunk.error}`);
    if (chunk.message?.content) {
      reply.content += chunk.message.content;
      emit({ type: "text", delta: chunk.message.content });
    }
    if (chunk.message?.tool_calls?.length) reply.tool_calls = [...(reply.tool_calls ?? []), ...chunk.message.tool_calls];
  };
  for await (const bytes of res.body) {
    buffer += decoder.decode(bytes, { stream: true });
    const lines = buffer.split("\n");
    buffer = lines.pop() ?? "";
    lines.forEach(handle);
  }
  handle(buffer + decoder.decode());
  return reply;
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

  async chat(history, context, emit) {
    const messages: OllamaMessage[] = [{ role: "system", content: systemPrompt(context.username) }, ...history];
    const steps: ToolStep[] = [];

    for (let i = 0; i < MAX_ITERATIONS; i++) {
      if (i > 0) emit({ type: "turn" });
      const message = await streamChat(messages, emit);
      messages.push(message);

      if (!message.tool_calls?.length) return { reply: message.content.trim(), steps };

      for (const call of message.tool_calls) {
        const result = await runTool(call.function.name, call.function.arguments, context);
        steps.push(result.step);
        emit({ type: "step", step: result.step });
        messages.push({ role: "tool", tool_name: call.function.name, content: result.output });
      }
    }

    throw new Error(`Stopped after ${MAX_ITERATIONS} tool rounds without a final answer.`);
  },
};
