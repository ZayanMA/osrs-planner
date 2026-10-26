/**
 * Turns OSRS Wiki wikitext into readable markdown for the local mirror: links become
 * plain text, common templates become words ("{{SCP|Attack|40}}" -> "40 Attack"), drop
 * tables become lists and the page's infobox is pulled out as structured fields.
 */

interface Template {
  name: string;
  /** Positional params, already converted. */
  args: string[];
  /** Named params, already converted. */
  params: Record<string, string>;
}

/** How a line holding the wiki's {{Obsolete}} notice starts; sections.ts finds the parts of a page it covers by it. */
export const OUT_OF_DATE = "Out of date:";

export interface ConvertOptions {
  /** Keep links as markdown links to the page they point to, "[the Guildmaster](<Guildmaster>)", rather than plain text. */
  links?: boolean;
  /** Keep [[File:]] images as markdown images under images/, for the sync to download. */
  images?: boolean;
}

/**
 * The options of the conversion under way. Conversion is synchronous, so convertWikitext sets them
 * for the length of one call rather than threading them through every helper.
 */
let options: ConvertOptions = {};
/** Images seen during the conversion under way, by the file name they're saved under. */
let seenImages = new Map<string, ImageRef>();
/**
 * Stand-ins for the "<" and ">" around link destinations ("[Duke Horacio](<Duke Horacio>)", which
 * markdown needs for spaces), so the HTML tag stripping doesn't take them for tags.
 */
const LT = "\u0001";
const GT = "\u0002";

export interface ImageRef {
  /** The wiki's file name, without "File:". */
  file: string;
  /** What the image is saved as in the quest's images folder. */
  name: string;
  caption: string;
}

/** A link target as the wiki's page title: "Magic_door_(Thalzar's_room)" -> "Magic door (Thalzar's room)", "silk" -> "Silk". */
export function pageTitle(target: string): string {
  const t = target.replace(/_/g, " ").replace(/#.*$/, "").replace(/\s+/g, " ").replace(/^:/, "").trim();
  return t.charAt(0).toUpperCase() + t.slice(1);
}

/** A wiki file name as a file name that's safe on Windows. */
export const imageName = (file: string) => file.replace(/[<>:"/\\|?*]/g, "-");

/**
 * A [[File:...]] used as an inline icon (a bare badge, an item sprite linking somewhere, anything 50px or
 * smaller), not an image worth keeping. Maps and diagrams come with a size, a frame or a caption.
 */
export function isIcon(parts: string[]): boolean {
  return !parts.some((p) => p.trim()) || parts.some((p) => /^\s*link\s*=/i.test(p) || (/^\s*(\d+)(x\d+)?px\s*$/i.test(p) && Number(/\d+/.exec(p)![0]) <= 50));
}

/** The caption of a [[File:...]] link: its last part that isn't a layout option. */
function imageCaption(parts: string[]): string {
  const option = /^\s*(thumb|thumbnail|frame|framed|frameless|border|left|right|center|centre|none|upright.*|baseline|middle|sub|super|top|text-top|bottom|text-bottom|\d*x?\d+px|(link|alt|class|page|lang)\s*=.*)\s*$/i;
  const caption = parts.filter((p) => !option.test(p)).pop() ?? "";
  return replaceLinks(caption).replace(/'{2,}/g, "").trim();
}

/** Index just past the "}}" / "]]" that closes the opener at `start`, or -1. */
export function findClose(text: string, start: number, open: string, close: string): number {
  let depth = 0;
  for (let i = start; i < text.length - 1; i++) {
    const pair = text.slice(i, i + 2);
    if (pair === open) {
      depth++;
      i++;
    } else if (pair === close) {
      depth--;
      i++;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

/** Splits on "|" that isn't inside a nested template or link. */
export function splitTopLevel(text: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let last = 0;
  for (let i = 0; i < text.length; i++) {
    const pair = text.slice(i, i + 2);
    if (pair === "{{" || pair === "[[") {
      depth++;
      i++;
    } else if (pair === "}}" || pair === "]]") {
      depth--;
      i++;
    } else if (text[i] === "|" && depth === 0) {
      parts.push(text.slice(last, i));
      last = i + 1;
    }
  }
  parts.push(text.slice(last));
  return parts;
}

/** The named params of the first {{name ...}} template in raw wikitext, unconverted; undefined if there's none. */
export function rawTemplateParams(text: string, name: string): Record<string, string> | undefined {
  const m = new RegExp(`\\{\\{\\s*${name.replace(/ /g, "[ _]")}\\s*[|}]`, "i").exec(text);
  if (!m) return undefined;
  const end = findClose(text, m.index, "{{", "}}");
  if (end === -1) return undefined;
  const params: Record<string, string> = {};
  for (const part of splitTopLevel(text.slice(m.index + 2, end - 2)).slice(1)) {
    const eq = part.indexOf("=");
    if (eq > 0 && !/[{[]/.test(part.slice(0, eq))) params[part.slice(0, eq).trim().toLowerCase()] = part.slice(eq + 1).trim();
  }
  return params;
}

/** A point on the game map: x and y in game tiles, plane is the floor (0 for the ground). */
export interface MapPoint {
  x: number;
  y: number;
  plane: number;
  /** Set when the point is on a separate map (a dungeon or instance, see RuneScape:Map/mapIDs) rather than the surface. */
  mapId?: number;
  /** A pin's label, e.g. "Chicken coop". */
  desc?: string;
}

/**
 * The points of every {{Map}} in raw wikitext: "{{Map|name=Oziach|3070,3517|mtype=pin}}",
 * "{{Map|x=3166|y=3288|plane=1}}" or pins written "x:3181,y:3288,desc:Chicken coop".
 */
export function mapPoints(raw: string): MapPoint[] {
  const points: MapPoint[] = [];
  for (const m of raw.matchAll(/\{\{\s*map\s*[|}]/gi)) {
    const end = findClose(raw, m.index, "{{", "}}");
    if (end === -1) continue;
    const parts = splitTopLevel(raw.slice(m.index + 2, end - 2)).slice(1).map((p) => p.trim());
    const named: Record<string, string> = {};
    const positional: string[] = [];
    for (const p of parts) {
      const eq = /^([\w ]+?)\s*=\s*([\s\S]*)$/.exec(p);
      if (eq) named[eq[1].toLowerCase()] = eq[2].trim();
      else positional.push(p);
    }
    const plane = Number(named.plane) || 0;
    const id = Number(named.mapid);
    // 0 is the surface and -1 lets the map pick; any other id is a map of its own.
    const mapId = Number.isInteger(id) && id > 0 ? { mapId: id } : {};
    const point = (x: number, y: number, p = plane, desc?: string) => {
      if (Number.isFinite(x) && Number.isFinite(y)) points.push({ x, y, plane: p, ...mapId, ...(desc ? { desc } : {}) });
    };
    const before = points.length;
    for (const p of positional) {
      const xy = /^(-?\d+)\s*,\s*(-?\d+)(?:\s*,\s*(\d+))?$/.exec(p);
      if (xy) {
        point(Number(xy[1]), Number(xy[2]), xy[3] ? Number(xy[3]) : plane);
        continue;
      }
      // Pins: comma separated key:value pairs.
      const pin = Object.fromEntries(p.split(",").map((kv) => kv.split(":").map((s) => s.trim())).filter((kv) => kv.length >= 2).map(([k, ...v]) => [k.toLowerCase(), v.join(":")]));
      if (pin.x && pin.y) point(Number(pin.x), Number(pin.y), pin.plane ? Number(pin.plane) : plane, pin.desc);
    }
    // x= and y= only centre the map when it has points of its own; otherwise they're the point.
    if (points.length === before && named.x && named.y) point(Number(named.x), Number(named.y));
  }
  return points;
}

export interface Place extends MapPoint {
  /** Which version of a multi-version page the point is for. */
  version?: string;
}

/** The map points in the page's first infobox ("map", or "map1", "map2"... with a version each), the first point of each. */
function infoboxPlaces(text: string): Place[] {
  const m = /\{\{\s*(infobox[ _][^|}\n]*?)\s*[|}]/i.exec(text);
  if (!m) return [];
  const params = rawTemplateParams(text.slice(m.index), m[1].replace(/[ _]+/g, " ").trim()) ?? {};
  const places: Place[] = [];
  for (const [k, v] of Object.entries(params)) {
    const n = /^map(\d*)$/.exec(k);
    if (!n) continue;
    const first = mapPoints(v)[0];
    if (!first) continue;
    const { desc: _desc, ...point } = first;
    const version = n[1] ? params[`version${n[1]}`] : undefined;
    places.push({ ...point, ...(version ? { version: inline(version).trim() } : {}) });
  }
  return places;
}

export const pointText = (p: MapPoint) => `${p.x},${p.y},${p.plane}${p.mapId ? ` (map ${p.mapId})` : ""}`;

/** One {{Chat option}}: what to press and what the option says. */
export interface ChatOption {
  /** The number (or letter) of the option, "✓" to accept a quest or "~" for any option. */
  key: string;
  text: string;
}

/** {{Chat option|2Can I have a quest?|accept|~}} args -> the options in order, as the wiki's module reads them. */
export function chatOptions(args: string[]): ChatOption[] {
  return args.map((a) => a.trim()).filter(Boolean).map((a) => {
    if (/^accept$/i.test(a)) return { key: "✓", text: "Accept the quest" };
    if (/^(any|~)$/i.test(a)) return { key: "~", text: "Any option" };
    const key = /^[?A-Za-z0-9#]/.exec(a)?.[0];
    return key ? { key, text: a.slice(1).trim() } : { key: "", text: a };
  });
}

/** How a step's dialogue options read in markdown: (options: 2 → "Can I have a quest?", 1 → "Yes"), or just the key when the wiki gives only that. */
export function chatText(opts: ChatOption[]): string {
  if (!opts.length) return "";
  return `(options: ${opts.map((o) => (o.key === "✓" || o.key === "~" ? `${o.key} (${o.text.toLowerCase()})` : !o.text ? o.key : o.key ? `${o.key} → "${o.text}"` : `"${o.text}"`)).join(", ")})`;
}

const ordinal = (n: number) => {
  const tens = n % 100;
  const suffix = tens >= 11 && tens <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th";
  return `${n}${suffix}`;
};

/** {{FloorNumber|uk=1}} -> "1st floor (UK) / 2nd floor (US)": the wiki numbers floors the British way. */
function floorText(uk: number, caps: boolean): string {
  if (uk < 0) return caps ? "Basement" : "basement";
  const gb = uk === 0 ? `${caps ? "Ground" : "ground"} floor` : `${ordinal(uk)} floor`;
  return `${gb} (UK) / ${ordinal(uk + 1)} floor (US)`;
}

function parseTemplate(inner: string): Template {
  const [rawName, ...rest] = splitTopLevel(inner);
  const t: Template = { name: rawName.trim().replace(/_/g, " ").toLowerCase(), args: [], params: {} };
  for (const part of rest) {
    const eq = part.indexOf("=");
    // "=" inside a nested template or link isn't a param name separator.
    const before = eq === -1 ? "" : part.slice(0, eq);
    if (eq !== -1 && !/[{[]/.test(before)) t.params[before.trim().toLowerCase()] = inline(part.slice(eq + 1)).trim();
    else t.args.push(inline(part).trim());
  }
  return t;
}

const DROP = new Set([
  "dropstablehead", "dropstablebottom", "dropstableheadalt", "refn", "efn", "citation", "external", "has quick guide",
  "questreqstart", "clear", "reflist", "notelist", "otheruses", "redirect", "about", "fact", "cn", "citation needed",
  "stub", "incomplete", "update", "relativelocation", "map", "listen", "sic", "anchor", "!", "=", "-", "toc", "dpl",
  "has calculator", "has strategy guide", "flipped", "hasdisambig", "combatstyles",
  "instance", "average drop value", "droplogproject", "hasstrategy", "loctablehead", "loctablebottom",
  "namedref", "subject changes header", "subject changes footer", "hastask",
  "slayerdropvaluetable", "dangerous", "emoteclueheader",
  // These list the page's own sources or uses with a live query; offline they only repeat its name.
  "drop sources", "used in recommended equipment",
]);

/** Shared drop tables a monster rolls on, by template name. */
const DROP_TABLES: Record<string, string> = {
  raredroptable: "Rare drop table",
  gemdroptable: "Gem drop table",
  herbdroplines: "Herb drop table",
  usefulherbdroplines: "Useful herb drop table",
  allotmentseeddroplines: "Allotment seed drop table",
  rareseeddroplines: "Rare seed drop table",
  treeherbseeddroplines: "Tree-herb seed drop table",
  uncommonseeddroplines: "Uncommon seed drop table",
};

/** Renders one template as text. Infoboxes are handled separately and render as nothing here. */
/**
 * Removes Gallery sections (images and their dates) and headings with nothing under them
 * before the next heading of the same or a higher level (Notes, References...).
 */
function dropEmptyHeadings(text: string): string {
  const lines = text.split("\n");
  const level = (line: string) => /^(#{1,6}) /.exec(line)?.[1].length ?? 0;
  const keep = lines.map(() => true);
  for (let i = 0; i < lines.length; i++) {
    const depth = level(lines[i]);
    if (!depth || !/^#+ Gallery\b/.test(lines[i])) continue;
    keep[i] = false;
    for (let j = i + 1; j < lines.length && !(level(lines[j]) && level(lines[j]) <= depth); j++) keep[j] = false;
  }
  // Walk backwards so a heading whose only children were empty headings goes too.
  for (let i = lines.length - 1; i >= 0; i--) {
    const depth = level(lines[i]);
    if (!depth) continue;
    let j = i + 1;
    while (j < lines.length && (!keep[j] || !lines[j].trim())) j++;
    if (j === lines.length || (level(lines[j]) && level(lines[j]) <= depth)) keep[i] = false;
  }
  return lines.filter((_, i) => keep[i]).join("\n").replace(/\n{3,}/g, "\n\n").trim();
}

function renderTemplate(t: Template): string {
  const { name, args, params } = t;
  const a0 = args[0] ?? "";
  if (name.startsWith("#") || name.startsWith("cite") || DROP.has(name)) return "";
  // The first infobox becomes the page's fields; later ones (e.g. item combat bonuses) stay as text.
  if (name.startsWith("infobox")) return renderFields(params);
  if (name.startsWith("navbox") || name.endsWith(" navbox") || name.endsWith(" nav")) return "";
  if (name.endsWith("droptableinfo")) return "";
  if (DROP_TABLES[name] || /drop ?(table|lines)$/.test(name)) return `- ${DROP_TABLES[name] ?? name}${a0 ? ` (${a0})` : ""}`;

  switch (name) {
    case "scp":
    case "skill clickpic": {
      const level = args[1] ?? params.level ?? "";
      if (/^quests?$/i.test(a0)) return level;
      return level ? `${level} ${a0}` : a0;
    }
    case "plink":
    case "plinkp":
    case "plinkt":
    case "plinkcontents":
      return params.txt || params.text || a0;
    case "coins":
      return `${a0} coins`;
    case "kg":
      return `${a0} kg`;
    case "nowrap":
    case "nobr":
    case "tooltip":
    case "hover":
      return a0;
    case "boostable":
      return /^y/i.test(a0) ? " (boostable)" : /^n/i.test(a0) ? " (not boostable)" : "";
    case "main":
      return `(Main article: ${args.join(", ")})`;
    case "see also":
      return `(See also: ${args.join(", ")})`;
    case "members":
      return /^y/i.test(a0) ? "(members)" : "";
    case "dropsline": {
      const qty = params.quantity ? ` × ${params.quantity}` : "";
      const rarity = params.rarity ? ` (${params.rarity}${params.raritynotes ? `, ${params.raritynotes}` : ""})` : "";
      // Each DropsLine sits on its own source line already, so no newline of its own.
      return `- ${params.name ?? a0}${qty}${rarity}`;
    }
    case "mmgsection":
      return a0; // The guide's name; its other params only say which monster.
    case "obsolete": {
      // The notice the wiki puts on a page or section an update has made unreliable; on its own line, so it reads as one.
      const update = params.update ? ` (${params.update.replace(/^Update:/i, "")})` : "";
      return `\n${OUT_OF_DATE} the wiki warns this may no longer be accurate after an update${update}.${a0 ? ` Reason: ${a0}` : ""}\n`;
    }
    case "dropslineclue":
      return `- Clue scroll (${params.type ?? a0})${params.rarity ? ` (${params.rarity})` : ""}`;
    case "subject changes": {
      const update = params.update ? ` (${params.update})` : "";
      // Template params skip the block-level pass, so list markers inside them are still wikitext.
      // A one-line change written as a list item would otherwise read "date: - change".
      const change = (params.change ?? "").replace(/^\*+\s*(?![^]*\n\*)/, "").replace(/^\*+\s*/gm, "- ").replace(/\n/g, "\n  ");
      const when = params.date || update ? `${params.date ?? ""}${update}: `.trimStart() : "";
      return `- ${when}${change}`;
    }
    case "locline": {
      const levels = params.levels ? ` (level ${params.levels})` : "";
      return `- ${params.location || params.name || a0}${levels}`;
    }
    case "emoteclue": {
      // An emote clue step an item is worn for; its cost params are GE prices, which aren't worth keeping.
      // A bare {{EmoteClue}} on an item page looks its steps up live, so there's nothing to keep.
      if (!params.emote) return "";
      const items = Object.entries(params).filter(([k, v]) => /^item\d+$/.test(k) && v).map(([, v]) => v);
      const tier = params.tier ? `${params.tier.charAt(0).toUpperCase()}${params.tier.slice(1)} emote clue` : "Emote clue";
      return `- ${tier}: ${params.emote ?? ""}${params.location ? ` at ${params.location}` : ""}${items.length ? `, wearing ${items.join(", ")}` : ""}`;
    }
    case "brimstone rarity": {
      // The wiki works the key's rate out from the monster's combat level.
      const level = Number(a0.replace(/,/g, ""));
      if (!level) return a0;
      const denom = level < 100 ? 0.2 * (level - 100) ** 2 + 100 : Math.max(50, -0.2 * level + 120);
      return `1/${Math.round(denom)}`;
    }
    case "colour":
    case "color":
      return args[1] ?? a0;
    case "fairycode":
      // {{Fairycode|CIS}} shows the code's letters as fairy ring icons on the wiki; text reads as its code.
      return a0 ? `(fairy ring ${a0.toUpperCase()})` : "";
    case "chat option":
    case "chat options":
      return chatText(chatOptions(args));
    case "floornumber":
    case "floor": {
      const uk = Number(params.uk ?? a0);
      return (params.uk ?? a0) !== "" && Number.isInteger(uk) ? floorText(uk, /^y/i.test(params.caps ?? "")) : "";
    }
    case "quest details page":
      // A quick guide's details are the quest page's, which sits next to it as overview.md.
      return `See the quest's own page, ${options.links ? `[${a0}](overview.md)` : a0}, for its requirements, items needed and other details.`;
    case "quest rewards page":
      return `See the quest's own page, ${options.links ? `[${a0}](overview.md)` : a0}, for its rewards.`;
    case "optimal quest":
      // The optimal quest guide's total experience in each skill after a quest.
      return Object.entries(params).map(([skill, xp]) => `${skill.charAt(0).toUpperCase()}${skill.slice(1)} ${xp} xp`).join(", ");
    case "recommended equipment":
    case "quest details":
    case "mmgtable":
    case "diary tasks":
      return renderFields(params, args);
  }

  // Unknown templates: big ones (lots of named fields) keep their fields, short ones keep their text.
  const named = Object.entries(params).filter(([, v]) => v);
  if (named.length >= 2) return renderFields(params, args);
  return args.filter(Boolean).join(", ");
}

function renderFields(params: Record<string, string>, args: string[] = []): string {
  const lines = Object.entries(params)
    .filter(([k, v]) => v && !/^(image|map|.*map|.*image)\d*$/.test(k))
    .map(([k, v]) => {
      const label = k.charAt(0).toUpperCase() + k.slice(1).replace(/_/g, " ");
      return v.includes("\n") ? `\n${label}:\n${v}` : `\n${label}: ${v}`;
    });
  const extra = args.filter(Boolean).map((v) => `\n${v}`);
  return `${lines.join("")}${extra.join("")}\n`;
}

function replaceTemplates(text: string, render: (t: Template) => string): string {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const start = text.indexOf("{{", i);
    if (start === -1) break;
    // "{{{param}}}" is template-parameter syntax; skip past it.
    const end = findClose(text, start, "{{", "}}");
    if (end === -1) break;
    out += text.slice(i, start) + render(parseTemplate(text.slice(start + 2, end - 2)));
    i = end;
  }
  return out + text.slice(i);
}

function replaceLinks(text: string): string {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const start = text.indexOf("[[", i);
    if (start === -1) break;
    const end = findClose(text, start, "[[", "]]");
    if (end === -1) break;
    const inner = text.slice(start + 2, end - 2);
    const parts = splitTopLevel(inner);
    const target = parts[0].trim();
    let shown = "";
    const file = /^(?:file|image):\s*(.+)$/i.exec(target);
    if (file && options.images && !isIcon(parts.slice(1))) {
      const ref = { file: pageTitle(file[1]), name: imageName(pageTitle(file[1])), caption: imageCaption(parts.slice(1)) };
      seenImages.set(ref.name, ref);
      shown = `![${ref.caption.replace(/[[\]]/g, "")}](${LT}images/${ref.name}${GT})`;
    } else if (!/^(file|image|category|media|[a-z]{2,3}):/i.test(target)) {
      shown = parts.length > 1 ? parts[parts.length - 1] : target.replace(/^:/, "").split("#").pop()!;
      shown = replaceLinks(shown);
      const title = pageTitle(target);
      if (options.links && title && shown.trim()) shown = `[${shown}](${LT}${title}${GT})`;
    }
    // Trailing letters stick to the link in wikitext: [[plank]]s -> planks.
    out += text.slice(i, start) + shown;
    i = end;
  }
  return out + text.slice(i);
}

/** Converts a fragment (template param, cell, line) without block-level handling. */
function inline(text: string): string {
  return replaceLinks(replaceTemplates(text, renderTemplate))
    .replace(/\[(https?:\/\/[^\s\]]+)\s+([^\]]+)\]/g, "$2")
    .replace(/\[(https?:\/\/[^\s\]]+)\]/g, "$1")
    .replace(/'''''(.+?)'''''/g, "***$1***")
    .replace(/'''(.+?)'''/g, "**$1**")
    .replace(/''(.+?)''/g, "*$1*")
    // Some quick guides name a fairy ring as plain "fairy code CIS" (or "fairy code: CIS") rather than
    // the {{Fairycode}} template; keep it short and consistent as "(fairy ring CIS)". Codes only use
    // A-D, I-L, P-S in that order, and \b keeps a word that merely starts like one ("also") out. A code
    // already bracketed keeps just those brackets; one at the end of a bracketed phrase gets none of its own.
    .replace(/(\(\s*)?\bfairy\s+code\s*:?\s*([a-d][i-l][p-s])\b(\s*\))?/gi,
      (_m, open: string | undefined, code: string, close: string | undefined) => {
        const ring = `fairy ring ${code.toUpperCase()}`;
        return open ? `(${ring}${close ?? ""}` : close ? `${ring}${close}` : `(${ring})`;
      });
}

/**
 * A table cell's line breaks as text, so each row stays on one markdown line: "Quick<br>Guide" ->
 * "Quick Guide" in headers, "Hard diary:<br>53,000" -> "Hard diary: 53,000" and other breaks -> "; ".
 */
function oneLine(cell: string, header: boolean): string {
  return cell
    .replace(/\s*<br\s*\/?>\s*/gi, (_m, at: number, s: string) => (header ? " " : /[:;,]$/.test(s.slice(0, at).trimEnd()) ? " " : "; "))
    .replace(/\s*\n\s*/g, " ")
    .trim();
}

function convertTables(text: string): string {
  return text.replace(/^\{\|[\s\S]*?^\|\}/gm, (table) => {
    const rows: string[][] = [];
    let row: string[] = [];
    let caption = "";
    for (const raw of table.split("\n").slice(1, -1)) {
      const line = raw.trim();
      if (line.startsWith("|-")) {
        if (row.length) rows.push(row);
        row = [];
      } else if (line.startsWith("|+")) {
        caption = line.slice(2).trim();
      } else if (line.startsWith("!") || line.startsWith("|")) {
        const cells = line.slice(1).split(line.startsWith("!") ? /!!|\|\|/ : /\|\|/);
        for (const cell of cells) {
          // "style=... | content": the part after the first top-level pipe is the content.
          const parts = splitTopLevel(cell);
          const content = parts.length > 1 && /=/.test(parts[0]) && !/[[{]/.test(parts[0]) ? parts.slice(1).join("|") : cell;
          row.push(oneLine(content, line.startsWith("!")));
        }
      } else if (row.length) {
        row[row.length - 1] = oneLine(`${row[row.length - 1]} ${line}`, false);
      }
    }
    if (row.length) rows.push(row);
    // Drop columns with nothing in any row once converted, such as images. Only when every row lines up
    // with the header, since a short row's cells can't be matched to their columns.
    const kept = rows.filter((r) => r.some(Boolean));
    const blank = (cell = "") => !inline(cell).replace(/<[^>]*>/g, "").trim();
    const empty = kept.length > 1 && kept.every((r) => r.length === kept[0].length)
      ? new Set(kept[0].map((_, i) => i).filter((i) => kept.slice(1).every((r) => blank(r[i]))))
      : new Set<number>();
    const body = kept.map((r) => `| ${r.filter((_, i) => !empty.has(i)).join(" | ")} |`).join("\n");
    return `${caption ? `${caption}\n` : ""}${body}`;
  });
}

/**
 * "{{Checklist|*step|*step}}" -> its steps on lines of their own, as raw wikitext: template params are
 * converted inline, which would turn a step's leading bold into list markers.
 */
export function unwrapChecklists(text: string): string {
  let out = "";
  let i = 0;
  for (let m: RegExpExecArray | null; (m = /\{\{\s*checklist\s*\|/i.exec(text.slice(i))); ) {
    const start = i + m.index;
    const end = findClose(text, start, "{{", "}}");
    if (end === -1) break;
    out += `${text.slice(i, start)}\n${text.slice(start + m[0].length, end - 2).trim()}\n`;
    i = end;
  }
  return out + text.slice(i);
}

/**
 * "{{Multi Infobox|item1={{Infobox Monster ...}}|item2={{Infobox NPC ...}}}}" (or Switch infobox) -> the first nested
 * infobox, so it's picked up as the page's infobox instead of being flattened into the body.
 */
function unwrapMultiInfobox(text: string): string {
  const m = /\{\{\s*(?:multi|switch)[ _]infobox\b/i.exec(text);
  if (!m) return text;
  const end = findClose(text, m.index, "{{", "}}");
  if (end === -1) return text;
  const inner = text.slice(m.index + 2, end - 2);
  const box = /\{\{\s*infobox\b/i.exec(inner);
  const boxEnd = box ? findClose(inner, box.index, "{{", "}}") : -1;
  const first = box && boxEnd !== -1 ? inner.slice(box.index, boxEnd) : "";
  return text.slice(0, m.index) + first + text.slice(end);
}

/**
 * Multi-version infoboxes number their fields: version1 = Post-quest, combat1 = 732, combat2 = 392.
 * Folds each numbered field into one line next to its version names,
 * e.g. combat: "732 (Post-quest), 392 (Dragon Slayer II)", so a plain search for the field matches.
 */
function mergeVersions(fields: Record<string, string>): Record<string, string> {
  const versions = new Map<string, string>();
  for (const [k, v] of Object.entries(fields)) {
    const m = /^version(\d+)$/.exec(k);
    if (m) versions.set(m[1], v);
  }
  if (!versions.size) return fields;

  const out: Record<string, string> = {};
  const numbered = new Map<string, [string, string][]>();
  for (const [k, v] of Object.entries(fields)) {
    if (/^version\d+$/.test(k)) continue;
    const m = /^(.*?\D)(\d+)$/.exec(k);
    if (m && versions.has(m[2])) {
      if (!numbered.has(m[1])) numbered.set(m[1], []);
      numbered.get(m[1])!.push([m[2], v]);
      out[m[1]] ??= ""; // Holds the field's place; filled in below.
    } else {
      out[k] = v;
    }
  }
  for (const [base, values] of numbered) {
    // The same value in every version needs no labels.
    if (values.length === versions.size && new Set(values.map(([, v]) => v)).size === 1 && !out[base]) {
      out[base] = values[0][1];
      continue;
    }
    const merged = values.map(([n, v]) => `${v} (${versions.get(n)})`).join(", ");
    out[base] = out[base] ? `${out[base]}; ${merged}` : merged;
  }
  out.versions = [...versions.values()].join(", ");
  return out;
}

export interface FieldRow {
  field: string;
  /** Which version of a multi-version page this value is for, e.g. "Post-quest". */
  version?: string;
  value: string;
}

/** The same fields as mergeVersions, but one row per value instead of one merged line per field. */
function fieldRows(fields: Record<string, string>): FieldRow[] {
  const versions = new Map<string, string>();
  for (const [k, v] of Object.entries(fields)) {
    const m = /^version(\d+)$/.exec(k);
    if (m) versions.set(m[1], v);
  }
  return Object.entries(fields)
    .filter(([k]) => !/^version\d+$/.test(k))
    .map(([k, value]) => {
      const m = /^(.*?\D)(\d+)$/.exec(k);
      return m && versions.has(m[2]) ? { field: m[1], version: versions.get(m[2]), value } : { field: k, value };
    });
}

/** {{Infobox Bonuses}} params -> the names the game's equipment screen uses. */
const BONUS_NAMES: Record<string, string> = {
  astab: "stab attack", aslash: "slash attack", acrush: "crush attack", amagic: "magic attack", arange: "ranged attack",
  dstab: "stab defence", dslash: "slash defence", dcrush: "crush defence", dmagic: "magic defence", drange: "ranged defence",
  str: "melee strength", rstr: "ranged strength", mdmg: "magic damage", prayer: "prayer bonus", speed: "attack speed",
  attackrange: "attack range", combatstyle: "combat style",
};

export interface ConvertedPage {
  /** Fields from the page's first infobox, e.g. { members: "Yes", difficulty: "Experienced" }. */
  infobox: Record<string, string>;
  infoboxType?: string;
  /** The infobox fields as rows, one per version for multi-version pages. */
  fields: FieldRow[];
  markdown: string;
  /** First sentence of the intro. */
  summary: string;
  /** Where the page's infobox puts it on the game map, from its map field(s). */
  places: Place[];
  /** With the images option: the images the markdown shows, for the sync to download. */
  images: ImageRef[];
}

export function convertWikitext(wikitext: string, title?: string, opts: ConvertOptions = {}): ConvertedPage {
  options = opts;
  seenImages = new Map();
  try {
    return convert(wikitext, title);
  } finally {
    options = {};
    seenImages = new Map();
  }
}

/** Converts a fragment of wikitext (a line, a template param) on its own, to one line with plain text links and no images. */
export function convertFragment(text: string): string {
  return inline(text.replace(/<!--[\s\S]*?-->/g, "").replace(/<ref[^>/]*\/>/gi, "").replace(/<ref[^>]*>[\s\S]*?<\/ref>/gi, ""))
    .replace(/<br\s*\/?>/gi, " ")
    .replace(/<\/?[a-z][^>]*>/gi, "")
    .replace(/&nbsp;/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function convert(wikitext: string, title?: string): ConvertedPage {
  let infobox: Record<string, string> = {};
  let infoboxType: string | undefined;

  let text = unwrapChecklists(unwrapMultiInfobox(wikitext))
    .replace(/\{\{\s*PAGENAME\s*\}\}/g, title ?? "")
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<ref[^>/]*\/>/gi, "")
    .replace(/<ref[^>]*>[\s\S]*?<\/ref>/gi, "")
    .replace(/<gallery[^>]*>[\s\S]*?<\/gallery>/gi, "")
    .replace(/<(noinclude|includeonly)>[\s\S]*?<\/\1>/gi, "")
    .replace(/__[A-Z]+__/g, "");

  const places = infoboxPlaces(text);
  let rows: FieldRow[] = [];
  const clean = (params: Record<string, string>) => Object.fromEntries(
    Object.entries(params)
      .filter(([k, v]) => v && !/(image|map|^id\d*$|^aka$|^update\d*$|^removal|^dropversion)/.test(k))
      .map(([k, v]) => [k, v.replace(/\s*<br\s*\/?>\s*/gi, "; ")]),
  );

  // Pull out the first infobox as fields before the rest is flattened.
  text = replaceTemplates(text, (t) => {
    if (!infoboxType && t.name.startsWith("infobox")) {
      infoboxType = t.name.replace(/^infobox\s*/, "");
      infobox = mergeVersions(clean(t.params));
      rows = fieldRows(clean(t.params));
      // Coordinates rather than the map itself: "map: 3070,3517,0", plane last.
      if (places.length) {
        const shown = places.map((p) => `${pointText(p)}${p.version && places.length > 1 ? ` (${p.version})` : ""}`);
        infobox.map = [...new Set(shown)].join(", ");
        rows.push(...places.map((p) => ({ field: "map", ...(p.version ? { version: p.version } : {}), value: pointText(p) })));
      }
      return "";
    }
    // An item's combat bonuses sit in a second infobox; they belong with its other fields.
    if (t.name === "infobox bonuses" && infoboxType === "item") {
      const params = clean(t.params);
      for (const [k, v] of Object.entries(mergeVersions(params))) infobox[BONUS_NAMES[k] ?? k] ??= v;
      rows.push(...fieldRows(params).filter((r) => r.field !== "versions").map((r) => ({ ...r, field: BONUS_NAMES[r.field] ?? r.field })));
      return "";
    }
    return renderTemplate(t);
  });

  text = convertTables(text)
    // Block syntax first, while "*" and "#" at a line start can only mean lists:
    // bold ('''x''' -> **x**) and markdown headings (## x) would otherwise look like lists.
    .replace(/^(\*+)\s*/gm, (_m, stars: string) => `${"  ".repeat(stars.length - 1)}- `)
    .replace(/^(#+)\s*/gm, (_m, hashes: string) => `${"  ".repeat(hashes.length - 1)}1. `)
    .replace(/^(={2,6})\s*(.+?)\s*\1\s*$/gm, (_m, eq: string, title: string) => `${"#".repeat(eq.length)} ${title}`)
    .replace(/^;\s*(.+)$/gm, "'''$1'''")
    .replace(/^:+\s*/gm, "");
  text = inline(text)
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/?[a-z][^>]*>/gi, "")
    .replace(/&nbsp;/g, " ")
    // "{{SCP|Crafting|8}} [[Crafting]]" shows as icon + level + link; keep one skill name.
    .replace(/\b(\d[\d,]*) ([A-Z][a-z]+) \2\b/g, "$1 $2")
    .replace(/[ \t]+$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim()
    .replace(new RegExp(LT, "g"), "<")
    .replace(new RegExp(GT, "g"), ">");
  text = dropEmptyHeadings(text);

  const intro = text.split(/\n#/)[0].replace(/\*\*/g, "").replace(/\s+/g, " ").trim();
  const summary = (intro.match(/^.+?[.!?](?=\s|$)/)?.[0] ?? intro).slice(0, 300);
  // Only the images still in the text: ones in dropped templates or sections never show.
  const images = [...seenImages.values()].filter((img) => text.includes(`(<images/${img.name}>)`));
  return { infobox, infoboxType, fields: rows, markdown: text, summary, places, images };
}
