import { Button, Icon, type IconName } from "../ui";

const SUGGESTIONS: { icon: IconName; title: string; prompt: string }[] = [
  { icon: "coins", title: "Make money", prompt: "What's the best money maker I can do right now?" },
  { icon: "sparkle", title: "Find a goal", prompt: "I'm bored of grinding. What's something fun I could work towards?" },
  { icon: "book", title: "Pick quests", prompt: "Which quests would unlock the most for my account?" },
  { icon: "listChecks", title: "Make a plan", prompt: "Plan me towards Vorkath, with the steps in order." },
];

interface Props {
  username?: string;
  /** False while there's no usable AI or a reply is running. */
  canSend: boolean;
  onPick: (prompt: string) => void;
  onOpenAccount: () => void;
}

/** A new chat: a greeting and a few prompts to start from. */
export function EmptyChat({ username, canSend, onPick, onOpenAccount }: Props) {
  return (
    <div className="empty-chat">
      <h2 className="empty-title">{username ? `What's next for ${username}?` : "What are you working towards?"}</h2>
      <p className="empty-lede">
        Ask about money makers, quests, skills or gear. Answers come from your account and the OSRS Wiki.
      </p>
      {!username && (
        <div className="empty-account">
          <Icon name="user" size={16} />
          <span>Load your RuneScape name so answers fit your account.</span>
          <Button size="sm" onClick={onOpenAccount}>Load name</Button>
        </div>
      )}
      <ul className="suggestions">
        {SUGGESTIONS.map((s) => (
          <li key={s.title}>
            <button type="button" className="suggestion" onClick={() => onPick(s.prompt)} disabled={!canSend}>
              <span className="suggestion-icon"><Icon name={s.icon} size={16} /></span>
              <span className="suggestion-text">
                <span className="suggestion-title">{s.title}</span>
                <span className="suggestion-prompt">{s.prompt}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
