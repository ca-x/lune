import { useMemo } from "react";
import {
  client,
  savedFilms,
  type Collection,
  type Film,
  type Saved,
} from "./api";
import { usePlugins } from "./plugins";

type Artwork = { url: string; source: string };
type Identity = Pick<Film, "id" | "source" | "title" | "year">;

function artwork(
  raw: string | undefined,
  source: string,
  allowed: ReadonlySet<string> | undefined,
): Artwork | undefined {
  if (!raw || !allowed?.has(source)) return;
  try {
    const url = new URL(raw.startsWith("//") ? location.protocol + raw : raw);
    if (
      ["http:", "https:"].includes(url.protocol) &&
      url.href.startsWith(url.origin + "/")
    )
      return { url: url.href, source };
  } catch {
    /* An old record may contain a broken or relative address. */
  }
}

function titleKey(film: Identity) {
  if (!film.title || !/^\d{4}$/.test(film.year || "")) return;
  return JSON.stringify([
    film.title.normalize("NFKC").trim().replace(/\s+/gu, " ").toLowerCase(),
    film.year,
  ]);
}

// Only inspect material already received in this account. No searches or detail requests.
function cachedArt(allowed: ReadonlySet<string> | undefined, user: string, configVersion?: string) {
  const byId = new Map<string, Artwork>(),
    byTitle = new Map<string, Artwork>();
  const add = (film: Film) => {
    if (!allowed?.has(film.source)) return;
    const art = artwork(
      film.poster,
      film.poster_source || film.source,
      allowed,
    );
    if (!art) return;
    const id = JSON.stringify([film.source, film.id]);
    if (!byId.has(id)) byId.set(id, art);
    const key = titleKey(film);
    if (key && !byTitle.has(key)) byTitle.set(key, art);
  };
  if (user && allowed?.size) {
    for (const group of ["catalog-page", "source-search"]) {
      for (const [, data] of client.getQueriesData<{
        films?: Film[];
        results?: Film[];
      }>({ queryKey: [group, user, configVersion] }))
        (data?.films || data?.results || []).forEach(add);
    }
    for (const collection of ["/api/playrecords", "/api/favorites"])
      savedFilms(client.getQueryData<Collection>([collection])).forEach(add);
  }
  return (film: Identity) => {
    if (!allowed?.has(film.source)) return;
    return (
      byId.get(JSON.stringify([film.source, film.id])) ||
      byTitle.get(titleKey(film) || "")
    );
  };
}

export function usePlaybackPoster(
  film: Film,
  record?: Saved,
  favorite?: Saved,
) {
  const { user, configVersion, permissions } = usePlugins();
  const allowed = permissions?.playback.keys;
  return useMemo(() => {
    if (!allowed?.has(film.source)) return;
    return (
      artwork(film.poster, film.poster_source || film.source, allowed) ||
      artwork(
        record?.cover || record?.poster,
        record?.cover_source || film.source,
        allowed,
      ) ||
      artwork(
        favorite?.cover || favorite?.poster,
        favorite?.cover_source || film.source,
        allowed,
      ) ||
      cachedArt(allowed, user, configVersion)(film)
    );
  }, [film, record, favorite, allowed, user, configVersion]);
}

export function useSavedFilms(collection?: Collection) {
  return useSavedFilmArt(useMemo(() => savedFilms(collection), [collection]));
}

export function useSavedFilmArt(films: Film[]) {
  const { user, configVersion, permissions } = usePlugins();
  const allowed = permissions?.playback.keys;
  return useMemo(() => {
    let lookup: ReturnType<typeof cachedArt> | undefined;
    return films.map((film) => {
      if (!allowed?.has(film.source)) return { ...film, poster: "" };
      if (artwork(film.poster, film.poster_source || film.source, allowed))
        return film;
      lookup ??= cachedArt(allowed, user, configVersion);
      const known = lookup(film);
      return {
        ...film,
        poster: known?.url || "",
        poster_source: known?.source,
      };
    });
  }, [films, allowed, user, configVersion]);
}
