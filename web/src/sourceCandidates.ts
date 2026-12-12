import type { Film } from "./api";

export type SourceCandidate = Pick<
  Film,
  "id" | "source" | "source_name" | "title" | "year" | "douban_id"
>;

function normalized(title: string) {
  return title.normalize("NFKC").toLowerCase().trim().replace(/\s+/gu, " ");
}

export function matchesTitle(
  item: SourceCandidate,
  title: string,
  year?: string,
) {
  const known = (value?: string) => /^\d{4}$/.test(value || "");
  return (
    !!title.trim() &&
    normalized(item.title) === normalized(title) &&
    (!known(year) || !known(item.year) || item.year === year)
  );
}

export function candidateKey(item: SourceCandidate) {
  return JSON.stringify([item.source, item.id]);
}

// History state is optional and caller-controlled. Only copy catalogue identifiers.
export function candidateHints(state: unknown): SourceCandidate[] {
  if (!Array.isArray(state)) return [];
  return state.slice(0, 100).flatMap((item) => {
    if (
      !item ||
      typeof item.id !== "string" ||
      !item.id.trim() ||
      typeof item.source !== "string" ||
      !item.source.trim() ||
      typeof item.title !== "string" ||
      !item.title.trim()
    )
      return [];
    return [
      {
        source: item.source,
        id: item.id,
        title: item.title,
        source_name:
          (typeof item.source_name === "string" && item.source_name) ||
          item.source,
        year: typeof item.year === "string" ? item.year : undefined,
        ...(typeof item.douban_id === "string" || typeof item.douban_id === "number" ? { douban_id: item.douban_id } : {}),
      },
    ];
  });
}

export function matchingCandidates(
  items: SourceCandidate[],
  title: string,
  alias: string,
  year?: string,
) {
  const seen = new Set<string>();
  return items.filter((item) => {
    if (!matchesTitle(item, title, year) && !matchesTitle(item, alias, year))
      return false;
    const key = candidateKey(item);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}
