import { createSdkMcpServer, query, tool } from "@anthropic-ai/claude-agent-sdk";
import { systemPrompt } from "../prompt.js";
import { getSettings } from "../settings.js";
import { activeTools, runTool, type ToolStep } from "../tools.js";
import type { ChatTurn, Provider } from "./types.js";

/**
 * Runs the conversation through the Claude Code that the Agent SDK bundles, which
 * authenticates with whatever Claude account the host user is logged into. This app
 * never sees or stores those credentials.
 */

function transcript(history: ChatTurn[]): string {
  const last = history[history.length - 1];
  if (history.length === 1) return last.content;
  const earlier = history
    .slice(0, -1)
    .map((t) => `${t.role === "user" ? "Player" : "You"}: ${t.content}`)
    .join("\n\n");
  return `Conversation so far:\n\n${earlier}\n\nPlayer's new message:\n${last.content}`;
}

function subprocessEnv(): Record<string, string | undefined> {
  // The .env may hold ANTHROPIC_API_KEY for the API provider. Claude Code prefers an
  // API key over the user's login, so strip it here to keep this mode on the subscription.
  const { ANTHROPIC_API_KEY: _omit, ...rest } = process.env;
  return { ...rest, CLAUDE_AGENT_SDK_CLIENT_APP: "osrs-planner/0.1.0" };
}

export const claudeCodeProvider: Provider = {
  id: "claude-code",
  label: "Claude Code (your Claude login)",

  async status() {
    const { claudeCodeModel } = await getSettings();
    return { ready: true, detail: `Uses the Claude account you're logged into with Claude Code on this machine, model ${claudeCodeModel}.` };
  },

  async chat(history, username, emit) {
    const steps: ToolStep[] = [];
    const tools = activeTools();
    const server = createSdkMcpServer({
      name: "osrs",
      version: "0.1.0",
      tools: tools.map((t) =>
        tool(
          t.name,
          t.description,
          t.schema.shape,
          async (args) => {
            const result = await runTool(t.name, args);
            steps.push(result.step);
            emit({ type: "step", step: result.step });
            return { content: [{ type: "text", text: result.output }], isError: !result.ok };
          },
          { annotations: { readOnlyHint: true } },
        ),
      ),
    });

    const conversation = query({
      prompt: transcript(history),
      options: {
        systemPrompt: systemPrompt(username),
        model: (await getSettings()).claudeCodeModel,
        mcpServers: { osrs: server },
        // No built-in Claude Code tools (Bash, file edits, ...): only the OSRS tools.
        tools: [],
        allowedTools: tools.map((t) => `mcp__osrs__${t.name}`),
        permissionMode: "dontAsk",
        settingSources: [],
        persistSession: false,
        maxTurns: 25,
        includePartialMessages: true,
        env: subprocessEnv(),
      },
    });

    try {
      let turns = 0;
      for await (const message of conversation) {
        if (message.type === "stream_event") {
          const { event } = message;
          if (event.type === "message_start" && turns++ > 0) emit({ type: "turn" });
          if (event.type === "content_block_delta" && event.delta.type === "text_delta") {
            emit({ type: "text", delta: event.delta.text });
          }
          continue;
        }
        if (message.type !== "result") continue;
        if (message.subtype !== "success") throw new Error(`Claude Code stopped: ${message.subtype}`);
        // Auth and API failures arrive as a "success" result flagged is_error, with the message as the result text.
        if (message.is_error) throw new Error(message.result);
        return { reply: message.result, steps };
      }
    } catch (err) {
      if (err instanceof Error && /not logged in|\/login/i.test(err.message)) {
        throw new Error("Claude Code isn't logged in on this machine. Run `claude` in a terminal, use /login, then try again.");
      }
      throw err;
    }
    throw new Error("Claude Code returned no result.");
  },
};
