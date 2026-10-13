import type { ToolStep } from "../api";
import { Icon } from "../ui";
import { Markdown } from "./Markdown";
import { Sources } from "./Sources";
import { ToolTrace } from "./ToolTrace";

/** One assistant reply: what it checked, the answer, then its sources. */
export function Reply({ content, steps, live, error }: { content: string; steps?: ToolStep[]; live?: boolean; error?: boolean }) {
  if (error) {
    return (
      <div className="msg msg-error" role="alert">
        <Icon name="alert" size={16} />
        <div>
          <strong>That didn't work.</strong>
          <p>{content}</p>
        </div>
      </div>
    );
  }
  return (
    <div className={`msg msg-assistant${live ? " is-live" : ""}`}>
      {!!steps?.length && <ToolTrace steps={steps} live={live} />}
      {content ? (
        <div className="answer"><Markdown>{content}</Markdown></div>
      ) : (
        live && (
          <p className="thinking">
            <span className="spinner" aria-hidden />
            {steps?.length ? "Working it out…" : "Checking your account and the wiki…"}
          </p>
        )
      )}
      {!live && !!steps?.length && <Sources steps={steps} reply={content} />}
    </div>
  );
}
