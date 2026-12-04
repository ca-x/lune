/** Match a uniquely identifiable episode across independently ordered catalogues. */
function episodeId(label = "") {
  const clean = label.normalize("NFKC").trim().toLowerCase();
  const season =
    /^s(?:eason\s*)?0*(\d+)[\s._-]*e(?:p(?:isode)?)?\s*0*(\d+)$/.exec(clean);
  if (season) return `s${Number(season[1])}e${Number(season[2])}`;
  const number =
    /^(?:第\s*|e(?:p(?:isode)?)?[.\s-]*)?0*(\d+)\s*(?:集|话|期)?$/.exec(clean);
  if (number) return `e${Number(number[1])}`;
  return clean;
}
export function episodeIdentity(film: { episodes?: string[]; episodes_titles?: string[] }, index: number) {
  const count = film.episodes?.length ?? 0;
  if (!count || index < 1 || index > count) return;
  if (count === 1) return "single";
  const id = episodeId(film.episodes_titles?.[index - 1]);
  if (id && film.episodes_titles?.slice(0, count).filter((label) => episodeId(label) === id).length === 1)
    return `label:${id}`;
}
export function matchingEpisode(
  current: { episodes?: string[]; episodes_titles?: string[] },
  index: number,
  next: { episodes?: string[]; episodes_titles?: string[] },
) {
  const count = next.episodes?.length ?? 0;
  if (!count || index < 1 || index > (current.episodes?.length ?? 0)) return;
  if (count === 1 && current.episodes?.length === 1) return 1;
  const id = episodeId(current.episodes_titles?.[index - 1]);
  if (!id) return;
  const original = current.episodes_titles?.slice(0, current.episodes?.length);
  if (original?.filter((label) => episodeId(label) === id).length !== 1) return;
  const matching = next.episodes_titles
    ?.slice(0, count)
    .flatMap((label, i) => (episodeId(label) === id ? [i + 1] : []));
  if (matching?.length === 1) return matching[0];
}

export type PlaybackPosition = { seconds: number; duration: number };

export function canResumeAt({ seconds, duration }: PlaybackPosition, target: number) {
  const tolerance = Math.min(15, Math.max(1, duration * 0.03));
  return Number.isFinite(target) && duration > 0 &&
    Math.abs(target - duration) <= tolerance && seconds >= 0 &&
    seconds < duration && seconds < target - 0.1;
}
