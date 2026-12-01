import L from "leaflet";
import "leaflet/dist/leaflet.css";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import { Dialog, Icon, cx } from "../ui";
import "./questMap.css";

/** A place on the quest's map: where a step (or several) happens, or where the quest starts. */
export interface MapPoint {
  key: string;
  x: number;
  y: number;
  plane: number;
  /** A separate map (an instance, see RuneScape:Map/mapIDs); the main map, surface and dungeons, otherwise. */
  mapId?: number;
  /** What the pin says: a step number, or "S" for the start. */
  label: string;
  title: string;
  state: "start" | "done" | "current" | "todo";
  steps: { id: string; text: string }[];
}

interface Props {
  open: boolean;
  onClose: () => void;
  quest: string;
  points: MapPoint[];
  /** The point to centre on; all of them when null. */
  focus: string | null;
  /** Shows a step in the guide. */
  onView: (stepId: string) => void;
}

const FLOORS = ["Ground", "1st floor", "2nd floor", "3rd floor"];
/** The wiki's main map: the surface and the dungeons under it, in one. */
const MAIN_MAP = -1;
const mapOf = (p: MapPoint) => (p.mapId && p.mapId > 0 ? p.mapId : MAIN_MAP);
/** A square's centre: the game counts squares from their south-west corner, the map's y grows north. */
const at = (x: number, y: number) => L.latLng(y + 0.5, x + 0.5);
const BLANK = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";

/** The wiki's map at a point, for the link out: zoom/mapID/plane/x/y. */
export const wikiMapLink = (p: { x: number; y: number; plane: number; mapId?: number }) =>
  `https://maps.runescape.wiki/osrs/#3/${p.mapId ?? 0}/${p.plane}/${p.x}/${p.y}`;

/** Asked once a session: where the wiki's tiles are this week. Asked again if it failed. */
let tilesBase: Promise<string> | undefined;
function loadTiles() {
  tilesBase ??= api.worldMap().then((m) => m.tiles, (err) => {
    tilesBase = undefined;
    throw err;
  });
  return tilesBase;
}

/** The quest's places on the wiki's world map, in a dialog: the step being looked at, or every step and the start. */
export default function QuestMap({ open, onClose, quest, points, focus, onView }: Props) {
  const focused = points.find((p) => p.key === focus) ?? null;
  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={focused ? focused.title : `${quest}: where to go`}
      className="qmap-dialog"
      footer={
        <>
          <Legend />
          {focused && (
            <a className="qmap-out" href={wikiMapLink(focused)} target="_blank" rel="noopener noreferrer">
              Open on the wiki's map<Icon name="external" size={12} />
            </a>
          )}
        </>
      }
    >
      <WorldMap points={points} focused={focused} onView={(id) => {
        onClose();
        onView(id);
      }} />
    </Dialog>
  );
}

function Legend() {
  return (
    <ul className="qmap-legend" aria-label="Pins">
      <li><span className="qmap-pin is-current" aria-hidden="true" />Now</li>
      <li><span className="qmap-pin is-todo" aria-hidden="true" />To do</li>
      <li><span className="qmap-pin is-done" aria-hidden="true" />Done</li>
      <li><span className="qmap-pin is-start" aria-hidden="true" />Start</li>
    </ul>
  );
}

function WorldMap({ points, focused, onView }: { points: MapPoint[]; focused: MapPoint | null; onView: (stepId: string) => void }) {
  const el = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const tiles = useRef<L.TileLayer | null>(null);
  const pins = useRef<L.LayerGroup | null>(null);
  const [base, setBase] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The map and floor shown: the focused point's, else the main map and the floor most points are on.
  const mapId = focused ? mapOf(focused) : MAIN_MAP;
  const [plane, setPlane] = useState(() => focused?.plane ?? mostCommon(points.filter((p) => mapOf(p) === mapId).map((p) => p.plane)) ?? 0);
  const shown = useMemo(() => points.filter((p) => mapOf(p) === mapId), [points, mapId]);
  const planeRef = useRef(plane);
  planeRef.current = plane;
  // Read when a popup's button is pressed, so a new function each render doesn't rebuild the pins (and close the popup).
  const onViewRef = useRef(onView);
  onViewRef.current = onView;

  useEffect(() => {
    let live = true;
    loadTiles().then((b) => live && setBase(b), (err) => live && setError(err instanceof Error ? err.message : String(err)));
    return () => {
      live = false;
    };
  }, []);

  // The map itself, once the tiles are known.
  useEffect(() => {
    if (!base || !el.current) return;
    const m = L.map(el.current, { crs: L.CRS.Simple, minZoom: -2, maxZoom: 5, zoomSnap: 1, attributionControl: true });
    m.attributionControl.setPrefix(false).addAttribution('Map © <a href="https://oldschool.runescape.wiki/" target="_blank" rel="noopener noreferrer">OSRS Wiki</a>');
    const Tiles = L.TileLayer.extend({
      // Leaflet's tile rows grow south; the wiki's grow north from the bottom of the world.
      getTileUrl: (c: L.Coords) => `${base}/${mapId}/${c.z}/${planeRef.current}_${c.x}_${-c.y - 1}.png`,
    }) as unknown as typeof L.TileLayer;
    tiles.current = new Tiles("", { minNativeZoom: -2, maxNativeZoom: 3, noWrap: true, errorTileUrl: BLANK, tileSize: 256 }).addTo(m);
    pins.current = L.layerGroup().addTo(m);
    map.current = m;
    const visible = shown.filter((p) => p.plane === planeRef.current);
    if (focused) m.setView(at(focused.x, focused.y), 3);
    else if (visible.length) m.fitBounds(L.latLngBounds(visible.map((p) => at(p.x, p.y))).pad(0.3), { maxZoom: 2 });
    else m.setView(at(3222, 3218), 0);
    // The dialog may still be settling its size.
    const id = requestAnimationFrame(() => m.invalidateSize());
    return () => {
      cancelAnimationFrame(id);
      m.remove();
      map.current = tiles.current = pins.current = null;
    };
    // Built once per opening; the floor and the pins change below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [base, mapId]);

  useEffect(() => {
    tiles.current?.redraw();
  }, [plane]);

  // The pins: the floor shown in full, other floors faded.
  useEffect(() => {
    const group = pins.current;
    if (!group) return;
    group.clearLayers();
    const ordered = [...shown].sort((a, b) => Number(a.plane === plane) - Number(b.plane === plane) || Number(a === focused) - Number(b === focused));
    for (const p of ordered) {
      const other = p.plane !== plane;
      const marker = L.marker(at(p.x, p.y), {
        icon: L.divIcon({
          className: "",
          html: `<span class="${cx("qmap-pin", `is-${p.state}`, other && "is-other-floor", p === focused && "is-focus")}">${escape(p.label)}</span>`,
          iconSize: [28, 28],
          iconAnchor: [14, 14],
        }),
        title: other ? `${p.title} (${FLOORS[p.plane] ?? `floor ${p.plane}`})` : p.title,
        zIndexOffset: p === focused ? 1000 : 0,
        riseOnHover: true,
      });
      marker.bindPopup(() => popup(p, other ? () => setPlane(p.plane) : null, (id) => onViewRef.current(id)), { minWidth: 220, maxWidth: 320 });
      group.addLayer(marker);
    }
  }, [base, shown, plane, focused]);

  const floors = [...new Set([0, plane, ...shown.map((p) => p.plane)])].sort();

  return (
    <div className="qmap">
      {floors.length > 1 && (
        <div className="qmap-floors" role="group" aria-label="Floor">
          {floors.map((f) => (
            <button key={f} type="button" aria-pressed={f === plane} className={cx(f === plane && "is-on")} onClick={() => setPlane(f)}>
              {FLOORS[f] ?? `Floor ${f}`}
              {shown.some((p) => p.plane === f) && <span className="qmap-floor-count num">{shown.filter((p) => p.plane === f).length}</span>}
            </button>
          ))}
        </div>
      )}
      <div ref={el} className="qmap-canvas" role="application" aria-label="World map. Drag to move, scroll or use the buttons to zoom." />
      {!base && (
        <div className="qmap-status">
          {error ? <><Icon name="alert" size={16} />Couldn't load the wiki's map: {error}</> : "Loading the map…"}
        </div>
      )}
    </div>
  );
}

/** A pin's popup: its steps, each with a button to show it in the guide. */
function popup(p: MapPoint, goToFloor: (() => void) | null, onView: (stepId: string) => void): HTMLElement {
  const box = document.createElement("div");
  box.className = "qmap-popup";
  const h = document.createElement("strong");
  h.textContent = p.title;
  box.append(h);
  if (goToFloor) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "qmap-popup-floor";
    b.textContent = `On the ${(FLOORS[p.plane] ?? `floor ${p.plane}`).toLowerCase()}: show it`;
    b.onclick = goToFloor;
    box.append(b);
  }
  if (p.steps.length) {
    const ol = document.createElement("ol");
    for (const s of p.steps) {
      const li = document.createElement("li");
      const b = document.createElement("button");
      b.type = "button";
      const num = document.createElement("span");
      num.className = "num";
      num.textContent = s.id;
      const text = document.createElement("span");
      text.textContent = s.text;
      b.append(num, text);
      b.onclick = () => onView(s.id);
      li.append(b);
      ol.append(li);
    }
    box.append(ol);
  }
  return box;
}

function mostCommon(values: number[]): number | undefined {
  const counts = new Map<number, number>();
  for (const v of values) counts.set(v, (counts.get(v) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1])[0]?.[0];
}

const escape = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
