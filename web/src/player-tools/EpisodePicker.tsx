import { useState, type ReactNode } from "react";
import { Play } from "lucide-react";
import type { Text } from "../PlayerTools";

// Catalogs commonly use the same ordinal with different prefixes and padding.
export function episodeName(raw: string | undefined, n: number, t: Text) {
  const title = raw?.trim() || "";
  const ordinal = title.match(
    /^(?:(?:episode|ep\.?|e)\s*|第\s*)?(\d+)(?:\s*[集话話期])?$/i,
  );
  if (ordinal && Number(ordinal[1]) === n) return "";
  return ordinal
    ? t(`第 ${Number(ordinal[1])} 集`, `Episode ${Number(ordinal[1])}`)
    : title;
}

const pageSize = 24;
export function EpisodePicker({
  count,
  titles,
  labels,
  current,
  choose,
  t,
  children,
}: {
  count: number;
  titles?: string[];
  labels?: { number: number; name: string; display?: string }[];
  current: number;
  choose: (n: number) => void;
  t: Text;
  children: ReactNode;
}) {
  const playingGroup = Math.floor((current - 1) / pageSize);
  const [browse, setBrowse] = useState({ current, group: playingGroup });
  if (browse.current !== current) setBrowse({ current, group: playingGroup });
  const group = browse.group;
  const first = group * pageSize + 1;
  const numbers = Array.from(
    { length: Math.min(pageSize, count - first + 1) },
    (_, index) => first + index,
  );
  const named = numbers.some((n) => episodeName(titles?.[n - 1], n, t));
  return (
    <section className="cinema-episodes" aria-labelledby="episode-heading">
      <div className="cinema-section-head">
        <h2 id="episode-heading">
          {t("选集", "Episodes")} <small>{count}</small>
        </h2>
        <div className="cinema-episode-controls">
          {count > pageSize && (
            <select
              aria-label={t("集数范围", "Episode range")}
              value={group}
              onChange={(event) =>
                setBrowse({ current, group: Number(event.target.value) })
              }
            >
              {Array.from({ length: Math.ceil(count / pageSize) }, (_, i) => (
                <option value={i} key={i}>
                  {i * pageSize + 1} – {Math.min(count, (i + 1) * pageSize)}
                </option>
              ))}
            </select>
          )}
          {children}
        </div>
      </div>
      <div className={`cinema-episode-grid${named ? " cinema-named" : ""}`}>
        {numbers.map((n) => {
          const name = episodeName(titles?.[n - 1], n, t);
          const label = labels?.[n - 1]?.name ?? t(`第 ${n} 集`, `Episode ${n}`);
          return (
            <button
              key={n}
              type="button"
              onClick={() => choose(n)}
              aria-label={name ? `${label} · ${name}` : label}
              aria-current={n === current ? "true" : undefined}
            >
              {n === current && (
                <Play size={12} fill="currentColor" aria-hidden="true" />
              )}
              <span>{labels?.[n - 1]?.display ?? String(labels?.[n - 1]?.number ?? n).padStart(2, "0")}</span>
              {name && <span className="cinema-episode-name">{name}</span>}
            </button>
          );
        })}
      </div>
    </section>
  );
}
