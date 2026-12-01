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
export function matchingEpisode(
  current: { episodes?: string[]; episodes_titles?: string[] },
  index: number,
  next: { episodes?: string[]; episodes_titles?: string[] },
) {
  const count = next.episodes?.length ?? 0;
  if (!count) return;
  if (count === 1 && current.episodes?.length === 1) return 1;
  const id = episodeId(current.episodes_titles?.[index - 1]);
  if (!id) return;
  const matching = next.episodes_titles
    ?.slice(0, count)
    .flatMap((label, i) => (episodeId(label) === id ? [i + 1] : []));
  if (matching?.length === 1) return matching[0];
}
