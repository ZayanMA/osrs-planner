import Anthropic from "@anthropic-ai/sdk";
import { z } from "zod";
import { config } from "../config.js";
import { systemPrompt } from "../prompt.js";
import { runTool, tools } from "../tools.js";
import type { Provider, ToolCallLog } from "./types.js";

const MAX_ITERATIONS = 20;

const apiTools: Anthropic.Beta.BetaTool[] = tools.map((t) => ({
  name: t.name,
  description: t.description,
  input_schema: z.toJSONSchema(t.schema) as Anthropic.Beta.BetaTool.InputSchema,
}));

let client: Anthropic | undefined;

export const anthropicApiProvider: Provider = {
  id: "anthropic-api",
  label: "Anthropic API key",

  async status() {
    return config.anthropic.apiKey
      ? { ready: true, detail: `Pay-per-use API, model ${config.anthropic.model}.` }
      : { ready: false, detail: "Set ANTHROPIC_API_KEY in backend/.env to enable." };
  },

  async chat(history, username) {
    if (!config.anthropic.apiKey) throw new Error("ANTHROPIC_API_KEY is not set.");
    client ??= new Anthropic({ apiKey: config.anthropic.apiKey });

    const messages: Anthropic.Beta.BetaMessageParam[] = history.map((t) => ({ role: t.role, content: t.content }));
    const toolCalls: ToolCallLog[] = [];

    for (let i = 0; i < MAX_ITERATIONS; i++) {
      const response = await client.beta.messages.create({
        model: config.anthropic.model,
        max_tokens: 16000,
        system: systemPrompt(username),
        tools: apiTools,
        messages,
        output_config: { effort: "medium" },
        // If a safety classifier declines, the API retries on a fallback model instead of refusing outright.
        betas: ["server-side-fallback-2026-07-01"],
        fallbacks: "default",
      });

      if (response.stop_reason === "pause_turn") {
        messages.push({ role: "assistant", content: response.content });
        continue;
      }

      const text = response.content
        .filter((b): b is Anthropic.Beta.BetaTextBlock => b.type === "text")
        .map((b) => b.text)
        .join("\n")
        .trim();

      if (response.stop_reason === "refusal") {
        return { reply: text || "Claude declined to answer that request.", toolCalls };
      }

      const toolUses = response.content.filter((b): b is Anthropic.Beta.BetaToolUseBlock => b.type === "tool_use");
      if (response.stop_reason !== "tool_use" || toolUses.length === 0) {
        if (response.stop_reason === "max_tokens") throw new Error("Response hit max_tokens before finishing.");
        return { reply: text, toolCalls };
      }

      messages.push({ role: "assistant", content: response.content });
      // All results go back in one user message so Claude keeps making parallel calls.
      const results = await Promise.all(
        toolUses.map(async (use): Promise<Anthropic.Beta.BetaToolResultBlockParam> => {
          const result = await runTool(use.name, use.input);
          toolCalls.push({ name: use.name, input: use.input, ok: result.ok });
          return { type: "tool_result", tool_use_id: use.id, content: result.output, is_error: !result.ok };
        }),
      );
      messages.push({ role: "user", content: results });
    }

    throw new Error(`Stopped after ${MAX_ITERATIONS} tool rounds without a final answer.`);
  },
};
