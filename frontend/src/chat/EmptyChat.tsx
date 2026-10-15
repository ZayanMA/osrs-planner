import type { FormEvent } from "react";
import { Button, Icon, Input, type IconName } from "../ui";
import { WikiMissingNote } from "../WikiSync";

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
  /** The name typed into the bar; shared with the account panel's box. */
  nameInput: string;
  onNameChange: (name: string) => void;
  onLoadName: (name: string) => void;
  nameLoading: boolean;
  nameError: string | null;
  /** True when there's no local wiki copy yet. */
  wikiMissing: boolean;
  onDownloadWiki: () => void;
}

/** A new chat: a greeting and a few prompts to start from. */
export function EmptyChat({ username, canSend, onPick, nameInput, onNameChange, onLoadName, nameLoading, nameError, wikiMissing, onDownloadWiki }: Props) {
  function submit(e: FormEvent) {
    e.preventDefault();
    if (nameInput.trim()) onLoadName(nameInput);
  }

  return (
    <div className="empty-chat">
      <h2 className="empty-title">{username ? `What's next for ${username}?` : "What are you working towards?"}</h2>
      <p className="empty-lede">
        Ask about money makers, quests, skills or gear. Answers come from your account and the OSRS Wiki.
      </p>
      {wikiMissing && (
        <WikiMissingNote onDownload={onDownloadWiki}>
          The local wiki copy hasn't been downloaded yet, so answers can't look things up in it and may miss detail.
        </WikiMissingNote>
      )}
      {!username && (
        <form className="empty-account" onSubmit={submit}>
          <Icon name="user" size={16} />
          <label htmlFor="empty-account-name">Load your RuneScape name so answers fit your account.</label>
          <div className="empty-account-row">
            <Input
              id="empty-account-name"
              size="sm"
              value={nameInput}
              onChange={(e) => onNameChange(e.target.value)}
              placeholder="Your RuneScape name"
              maxLength={12}
              autoComplete="off"
              invalid={!!nameError}
              aria-describedby={nameError ? "empty-account-error" : undefined}
            />
            <Button type="submit" size="sm" variant="primary" loading={nameLoading} disabled={!nameInput.trim()}>Load</Button>
          </div>
          {nameError && <p id="empty-account-error" className="empty-account-error" role="alert"><Icon name="alert" size={14} />{nameError}</p>}
        </form>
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
