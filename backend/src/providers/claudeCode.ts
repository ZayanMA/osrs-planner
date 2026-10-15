import { createSdkMcpServer, deleteSession, query, tool } from "@anthropic-ai/claude-agent-sdk";
import { mkdir } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";
import { systemPrompt } from "../prompt.js";
import { getSettings } from "../settings.js";
import { findClaude } from "./claudePath.js";
import { activeTools, runTool, type ToolContext, type ToolStep } from "../tools.js";
import type { ChatResult, ChatTurn, Emit, Provider } from "./types.js";

/**
 * Runs the conversation through the user's Claude Code (claudePath.ts says which), which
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

/**
 * Claude Code files its sessions under ~/.claude/projects by working directory. Running in a
 * folder of our own keeps the planner's sessions apart from the user's real projects.
 */
const SESSION_DIR = path.join(config.dataDir, "claude-code");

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
    const claude = findClaude();
    if (!claude.ok) return { ready: false, detail: claude.error };
    const { claudeCodeModel } = await getSettings();
    return { ready: true, detail: `Uses the Claude account you're logged into with Claude Code on this machine, model ${claudeCodeModel}.` };
  },

  async chat(history, context, emit, session) {
    if (session) {
      let started = false;
      try {
        return await run(history, context, (e) => ((started = true), emit(e)), session);
      } catch (err) {
        // Failing before any output means the session couldn't be loaded (cleaned up, say):
        // start a fresh one from the transcript. Later failures are real and go to the user.
        if (started) throw err;
        console.warn(`[claude-code] couldn't resume session ${session}:`, err instanceof Error ? err.message : err);
      }
    }
    return run(history, context, emit);
  },

  async forgetSession(session) {
    await deleteSession(session, { dir: SESSION_DIR }).catch(() => {}); // Already gone is fine.
  },
};

/** One reply: resuming a session sends only the new message, as the session already holds the rest. */
async function run(history: ChatTurn[], context: ToolContext, emit: Emit, session?: string): Promise<ChatResult> {
  const claude = findClaude();
  if (!claude.ok) throw new Error(claude.error);
  await mkdir(SESSION_DIR, { recursive: true });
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
          const result = await runTool(t.name, args, context);
          steps.push(result.step);
          emit({ type: "step", step: result.step });
          return { content: [{ type: "text", text: result.output }], isError: !result.ok };
        },
        { annotations: { readOnlyHint: !t.writes } },
      ),
    ),
  });

  const conversation = query({
    prompt: session ? history[history.length - 1].content : transcript(history),
    options: {
      systemPrompt: systemPrompt(context),
      model: (await getSettings()).claudeCodeModel,
      mcpServers: { osrs: server },
      // No built-in Claude Code tools (Bash, file edits, ...): only the OSRS tools.
      tools: [],
      allowedTools: tools.map((t) => `mcp__osrs__${t.name}`),
      permissionMode: "dontAsk",
      settingSources: [],
      cwd: SESSION_DIR,
      resume: session,
      maxTurns: 25,
      includePartialMessages: true,
      env: subprocessEnv(),
      pathToClaudeCodeExecutable: claude.path,
      executable: claude.executable,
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
      return { reply: message.result, steps, session: message.session_id };
    }
  } catch (err) {
    if (err instanceof Error && /not logged in|\/login/i.test(err.message)) {
      throw new Error("Claude Code isn't logged in on this machine. Run `claude` in a terminal, use /login, then try again.");
    }
    throw err;
  }
  throw new Error("Claude Code returned no result.");
}
