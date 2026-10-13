import Anthropic from "@anthropic-ai/sdk";
import { z } from "zod";
import { config } from "../config.js";
import { systemPrompt } from "../prompt.js";
import { getSettings } from "../settings.js";
import { activeTools, runTool, type ToolStep } from "../tools.js";
import type { Provider } from "./types.js";

const MAX_ITERATIONS = 20;

const apiTools = (): Anthropic.Beta.BetaTool[] => activeTools().map((t) => ({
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
      ? { ready: true, detail: `Pay-per-use API, model ${(await getSettings()).anthropicModel}.` }
      : { ready: false, detail: `Set ANTHROPIC_API_KEY in ${config.settingsLocation} to enable.` };
  },

  async chat(history, context, emit) {
    if (!config.anthropic.apiKey) throw new Error("ANTHROPIC_API_KEY is not set.");
    client ??= new Anthropic({ apiKey: config.anthropic.apiKey });
    const model = (await getSettings()).anthropicModel;
    // Haiku has no server-side refusal fallback; the other current models do.
    const fallback = model.includes("haiku")
      ? {}
      : { betas: ["server-side-fallback-2026-07-01"], fallbacks: "default" as const };

    const tools = apiTools();
    const messages: Anthropic.Beta.BetaMessageParam[] = history.map((t) => ({ role: t.role, content: t.content }));
    const steps: ToolStep[] = [];

    for (let i = 0; i < MAX_ITERATIONS; i++) {
      const stream = client.beta.messages.stream({
        model,
        max_tokens: 64000,
        system: systemPrompt(context.username),
        tools,
        messages,
        output_config: { effort: "medium" },
        // If a safety classifier declines, the API retries on a fallback model instead of refusing outright.
        ...fallback,
      });
      if (i > 0) emit({ type: "turn" });
      stream.on("text", (delta) => emit({ type: "text", delta }));
      const response = await stream.finalMessage();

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
        return { reply: text || "Claude declined to answer that request.", steps };
      }

      const toolUses = response.content.filter((b): b is Anthropic.Beta.BetaToolUseBlock => b.type === "tool_use");
      if (response.stop_reason !== "tool_use" || toolUses.length === 0) {
        if (response.stop_reason === "max_tokens") throw new Error("Response hit max_tokens before finishing.");
        return { reply: text, steps };
      }

      messages.push({ role: "assistant", content: response.content });
      // All results go back in one user message so Claude keeps making parallel calls.
      const results = await Promise.all(
        toolUses.map(async (use) => {
          const result = await runTool(use.name, use.input, context);
          emit({ type: "step", step: result.step });
          return result;
        }),
      );
      steps.push(...results.map((r) => r.step));
      messages.push({
        role: "user",
        content: results.map((r, i): Anthropic.Beta.BetaToolResultBlockParam => ({
          type: "tool_result",
          tool_use_id: toolUses[i].id,
          content: r.output,
          is_error: !r.ok,
        })),
      });
    }

    throw new Error(`Stopped after ${MAX_ITERATIONS} tool rounds without a final answer.`);
  },
};
