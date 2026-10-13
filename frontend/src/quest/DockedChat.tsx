import { useEffect, useRef, useState } from "react";
import { api, type ChatTarget, type Message, type ProviderId, type ToolStep } from "../api";
import "../chat/chat.css";
import { Composer } from "../chat/Composer";
import { Reply } from "../chat/Reply";
import { IconButton } from "../ui";

interface Props {
  username: string;
  target: ChatTarget;
  /** What the panel is about, e.g. the quest's name. */
  title: string;
  /** What to suggest asking, e.g. "Ask about step 12…". */
  placeholder: string;
  provider: ProviderId | undefined;
  /** Why the AI can't answer right now, if it can't. */
  unavailable?: string;
  onClose: () => void;
  /** A reply finished: the chat list (and anything the AI changed) needs refreshing. */
  onReplied: () => void;
}

/**
 * The chat beside a quest's guide or a group: one per quest or group, kept, so coming back carries on.
 * Every message tells the model which quest and step are open, so there's no need to say.
 */
export function DockedChat({ username, target, title, placeholder, provider, unavailable, onClose, onReplied }: Props) {
  const [chatId, setChatId] = useState<string | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  const [live, setLive] = useState<{ steps: ToolStep[]; text: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const key = "quest" in target ? `quest:${target.quest}` : `group:${target.group}`;

  useEffect(() => {
    let stale = false;
    setChatId(null);
    setMessages([]);
    setError(null);
    api.questChat(username, target)
      .then(async ({ chatId: id }) => {
        const chat = await api.chat(id);
        if (stale) return;
        setChatId(id);
        setMessages(chat.messages);
      })
      .catch((err) => !stale && setError(err instanceof Error ? err.message : String(err)));
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [username, key]);

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [messages, live]);

  async function send() {
    const content = draft.trim();
    if (!content || !chatId || !provider || live) return;
    setDraft("");
    const shown: Message[] = [...messages, { role: "user", content }];
    setMessages(shown);
    setLive({ steps: [], text: "" });
    try {
      const chat = await api.send(chatId, provider, content, username, (event) => {
        setLive((l) => {
          if (!l) return l;
          if (event.type === "step") return { ...l, steps: [...l.steps, event.step] };
          if (event.type === "text") return { ...l, text: l.text + event.delta };
          return { ...l, text: "" }; // New turn: what came before was interim.
        });
      }, target);
      setMessages(chat.messages);
    } catch (err) {
      setMessages([...shown, { role: "assistant", content: err instanceof Error ? err.message : String(err), error: true }]);
    } finally {
      setLive(null);
      onReplied();
    }
  }

  return (
    <aside className="quest-dock" aria-label={`Chat about ${title}`}>
      <header className="quest-dock-head">
        <div>
          <span className="plan-eyebrow">Chat</span>
          <h3>{title}</h3>
        </div>
        <IconButton icon="x" size="sm" label="Close the chat" onClick={onClose} />
      </header>
      <div className="quest-dock-messages">
        {error && <p className="plan-error" role="alert">{error}</p>}
        {!error && messages.length === 0 && !live && (
          <p className="muted quest-dock-empty">It already knows which quest and step you're on. Ask what to do, or say what you've done and it ticks the steps off.</p>
        )}
        {messages.map((m, i) =>
          m.role === "user" ? <div key={i} className="msg msg-user">{m.content}</div> : <Reply key={i} content={m.content} steps={m.steps} error={m.error} />,
        )}
        {live && <Reply content={live.text} steps={live.steps} live />}
        <div ref={endRef} />
      </div>
      <Composer
        value={draft}
        onChange={setDraft}
        onSend={send}
        placeholder={placeholder}
        disabledReason={unavailable ?? (!chatId ? "Opening the chat…" : live ? "Waiting for the reply…" : undefined)}
      />
    </aside>
  );
}
