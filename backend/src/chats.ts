import { randomUUID } from "node:crypto";
import { mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { config, type ProviderId } from "./config.js";
import type { ToolStep } from "./tools.js";

export interface StoredMessage {
  role: "user" | "assistant";
  content: string;
  steps?: ToolStep[];
  /** Failed replies are kept for the user to see but never sent back to the model. */
  error?: boolean;
  createdAt: string;
}

export interface Chat {
  id: string;
  title: string;
  username?: string;
  provider?: ProviderId;
  /** A provider session holding this chat's full context, tool results included, as of `covers` messages. */
  session?: { provider: ProviderId; id: string; covers: number };
  createdAt: string;
  updatedAt: string;
  messages: StoredMessage[];
}

export type ChatSummary = Omit<Chat, "messages">;

const dir = path.join(config.dataDir, "chats");
const ID = /^[0-9a-f-]{36}$/;

function fileFor(id: string): string {
  // Ids come from URLs, so only accept our own UUID format before touching the filesystem.
  if (!ID.test(id)) throw new Error("Invalid chat id");
  return path.join(dir, `${id}.json`);
}

export async function listChats(): Promise<ChatSummary[]> {
  await mkdir(dir, { recursive: true });
  const files = (await readdir(dir)).filter((f) => f.endsWith(".json"));
  const chats = await Promise.all(
    files.map(async (f) => {
      try {
        const { messages: _omit, ...summary } = JSON.parse(await readFile(path.join(dir, f), "utf8")) as Chat;
        return summary;
      } catch {
        return null; // Skip a corrupt file rather than failing the whole list.
      }
    }),
  );
  return chats.filter((c): c is ChatSummary => c !== null).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
}

export async function getChat(id: string): Promise<Chat | null> {
  try {
    return JSON.parse(await readFile(fileFor(id), "utf8")) as Chat;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") return null;
    throw err;
  }
}

export async function saveChat(chat: Chat): Promise<void> {
  await mkdir(dir, { recursive: true });
  const file = fileFor(chat.id);
  // Write then rename so a crash mid-write can't leave a half-written chat.
  await writeFile(`${file}.tmp`, JSON.stringify(chat, null, 2));
  await rename(`${file}.tmp`, file);
}

export async function createChat(username?: string): Promise<Chat> {
  const now = new Date().toISOString();
  const chat: Chat = { id: randomUUID(), title: "New chat", username, createdAt: now, updatedAt: now, messages: [] };
  await saveChat(chat);
  return chat;
}

export async function deleteChat(id: string): Promise<boolean> {
  const file = fileFor(id);
  try {
    await rm(file);
    return true;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") return false;
    throw err;
  }
}

export function titleFrom(text: string): string {
  const oneLine = text.replace(/\s+/g, " ").trim();
  return oneLine.length > 48 ? `${oneLine.slice(0, 47).trimEnd()}…` : oneLine;
}
