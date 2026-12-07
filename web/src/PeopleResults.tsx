import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { api, query } from "./api";
import { ListSkeleton } from "./ListSkeleton";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button } from "./ui";

type PersonWork = {
  id: string;
  title: string;
  image?: string;
  subtitle?: string;
  date?: string;
  rating?: string;
};
type PersonListing = { items: PersonWork[]; next?: string };

/// A bare name rarely matches a title, so the search page also asks Douban for
/// that person's filmography. Picking a result goes straight to the title.
export function PeopleResults({ term }: { term: string }) {
  const t = useText();
  const { permissions } = usePlugins();
  const enabled = permissions?.enabled.has("douban-catalog") === true;
  const [limit, setLimit] = useState(12);
  const path = query("/api/douban/person", { person: term });
  const people = useQuery<PersonListing>({
    queryKey: ["douban-person", term],
    enabled: enabled && term.trim().length > 0,
    queryFn: ({ signal }) => api<PersonListing>(path, { signal }),
    staleTime: 120_000,
    retry: false,
  });
  const items = people.data?.items ?? [];
  if (!enabled || !items.length) return null;
  const shown = items.slice(0, limit);
  // Douban writes "庆余年 第二季" while catalogues index "庆余年第二季".
  const libraryTerm = (title: string) => title.replace(/\s+/g, "");
  return (
    <section className="library-section" aria-labelledby="people-results-heading">
      <header className="section-head">
        <h2 id="people-results-heading">
          {t(`「${term}」的相关作品`, `Titles with ${term}`)}
        </h2>
        <div className="search-status" role="status">
          {t(`豆瓣 ${items.length} 项`, `${items.length} on Douban`)}
        </div>
      </header>
      <div className="poster-grid">
        {shown.map((work) => (
          <Link
            key={work.id}
            className="film-card"
            to={query("/search", { q: libraryTerm(work.title) })}
            title={t(`搜索片库：${work.title}`, `Search library: ${work.title}`)}
          >
            <span className="poster">
              {work.image ? (
                <img
                  src={work.image}
                  alt=""
                  loading="lazy"
                  decoding="async"
                  referrerPolicy="no-referrer"
                />
              ) : (
                <span className="poster-placeholder" aria-hidden="true" />
              )}
            </span>
            <strong dir="auto">{work.title}</strong>
            {(work.date || work.rating) && (
              <small>{[work.date, work.rating && `★ ${work.rating}`].filter(Boolean).join(" · ")}</small>
            )}
            {work.subtitle && <small dir="auto">{work.subtitle}</small>}
          </Link>
        ))}
      </div>
      {items.length > limit && (
        <div className="pagination">
          <Button className="secondary" onPress={() => setLimit((n) => n + 12)}>
            {t("显示更多", "Show more")}
          </Button>
        </div>
      )}
      {people.isFetching && !people.data && (
        <ListSkeleton variant="posters" count={6} label={null} />
      )}
    </section>
  );
}
