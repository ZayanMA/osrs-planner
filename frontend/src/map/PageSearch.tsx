import { useEffect, useId, useState } from "react";
import { api } from "../api";

type Result = { title: string; folder: string; via?: string };

/** A title search over the local copy, redirects included ("DS2" finds Dragon Slayer II). */
export default function PageSearch({ onPick, placeholder = "Find a page…" }: { onPick: (title: string) => void; placeholder?: string }) {
  const [text, setText] = useState("");
  const [results, setResults] = useState<Result[]>([]);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const listId = useId();

  useEffect(() => {
    const q = text.trim();
    if (!q) {
      setResults([]);
      return;
    }
    let stale = false;
    const timer = setTimeout(() => {
      api.searchWiki(q).then((r) => {
        if (stale) return;
        setResults(r);
        setActive(0);
      }).catch(() => !stale && setResults([]));
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [text]);

  function pick(r: Result | undefined) {
    if (!r) return;
    onPick(r.title);
    setText("");
    setOpen(false);
  }

  return (
    <div className="page-search">
      <input
        type="search"
        role="combobox"
        aria-expanded={open && results.length > 0}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-label="Find a page"
        placeholder={placeholder}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setOpen(true);
        }}
        onFocus={() => setOpen(true)}
        onBlur={() => setTimeout(() => setOpen(false), 150)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") setActive((a) => Math.min(a + 1, results.length - 1));
          else if (e.key === "ArrowUp") setActive((a) => Math.max(a - 1, 0));
          else if (e.key === "Enter") pick(results[active]);
          else if (e.key === "Escape") setOpen(false);
          else return;
          e.preventDefault();
        }}
      />
      {open && results.length > 0 && (
        <ul id={listId} role="listbox" className="page-search-results">
          {results.map((r, i) => (
            <li key={r.title} role="option" aria-selected={i === active} className={i === active ? "active" : ""} onMouseDown={() => pick(r)} onMouseEnter={() => setActive(i)}>
              <span>{r.title}</span>
              <small>{r.via ? `via "${r.via}" · ` : ""}{r.folder}</small>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
