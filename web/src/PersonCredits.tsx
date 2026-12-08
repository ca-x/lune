import { useQuery } from "@tanstack/react-query";
import type { MouseEvent } from "react";
import { ArrowLeft } from "lucide-react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { api, query } from "./api";
import { Empty, Button, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { useProviderPoster } from "./useProviderPoster";
import { personCreditsPath, libraryTerm, type PersonListing, type PersonRole } from "./personCredits";
import "./person-credits.css";

const roleLabel = (t: (zh: string, en: string) => string, role: PersonRole) =>
  role === "director" ? t("导演作品", "Directed titles") : t("演员作品", "Acting credits");

function WorkPoster({ image }: { image?: string }) {
  const src = useProviderPoster(image || "", "douban");
  return (
    <span className="poster">
      {src ? (
        <img src={src} alt="" loading="lazy" decoding="async" referrerPolicy="no-referrer" />
      ) : (
        <span className="poster-placeholder" aria-hidden="true" />
      )}
    </span>
  );
}

export default function PersonCredits() {
  const t = useText();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const person = params.get("q")?.trim() || "";
  const role: PersonRole = params.get("role") === "director" ? "director" : "actor";
  const page = Number(params.get("page")) > 0 ? Number(params.get("page")) : 1;
  const { permissions } = usePlugins();
  const enabled = permissions?.enabled.has("douban-catalog") === true && !!person;
  const path = personCreditsPath(person, role, String(page));
  const credits = useQuery<PersonListing>({
    queryKey: ["douban-person", person, role, page],
    enabled,
    queryFn: ({ signal }) => api<PersonListing>(path, { signal }),
    staleTime: 120_000,
    retry: false,
  });

  function search(value: string) {
    const next = new URLSearchParams();
    if (value.trim()) next.set("q", value.trim());
    next.set("role", role);
    setParams(next);
  }

  function choosePage(next: number) {
    setParams(new URLSearchParams({ q: person, role, page: String(next) }));
  }

  function back(event: MouseEvent<HTMLAnchorElement>) {
    if (!(window.history.state?.idx > 0) || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    void navigate(-1);
  }

  const items = credits.data?.items ?? [];
  const total = credits.data?.total ?? 0;
  const hasPrevious = page > 1;
  const hasNext = !!credits.data?.next;
  return (
    <div className="person-credits-page">
      <header className="person-credits-intro">
        <Link to="/" onClick={back} className="text-action person-credits-back" aria-label={t("返回", "Back")}>
          <ArrowLeft size={16} aria-hidden />{t("返回", "Back")}
        </Link>
        <p className="person-credits-kicker">{t("人物作品", "Filmography")}</p>
        <h1>{person ? `「${person}」` : t("按演员或导演查找", "Find an actor or director")}</h1>
        <p>{t(
          "这里只查询演员、导演参与的影视作品。点作品可继续在片库中搜索片名。",
          "This page lists film and series credits. Pick a title to search the library.",
        )}</p>
        <form className="person-credits-search" onSubmit={(event) => {
          event.preventDefault();
          const value = new FormData(event.currentTarget).get("person");
          if (typeof value === "string") search(value);
        }}>
          <label>
            <span>{t("姓名", "Name")}</span>
            <input name="person" key={person} defaultValue={person} maxLength={120} required
              placeholder={t("输入演员或导演姓名", "Enter an actor or director")} />
          </label>
          <label>
            <span>{t("身份", "Role")}</span>
            <select value={role} onChange={(event) => {
              setParams(new URLSearchParams({ q: person, role: event.target.value }));
            }}>
              <option value="actor">{t("演员", "Actor")}</option>
              <option value="director">{t("导演", "Director")}</option>
            </select>
          </label>
          <Button type="submit" className="primary">{t("查询作品", "Search credits")}</Button>
        </form>
      </header>

      <section className="library-section person-credits-results" aria-labelledby="person-credits-heading">
        <header className="section-head">
          <h2 id="person-credits-heading">{roleLabel(t, role)}</h2>
          <div className="search-status" role="status">
            {credits.isPending && enabled
              ? t("正在查询…", "Searching…")
              : total
                ? t(`豆瓣共 ${total} 项`, `${total} on Douban`)
                : t("豆瓣人物搜索", "Douban people search")}
          </div>
        </header>
        {!enabled ? (
          <Problem>{t("豆瓣目录尚未启用。", "Douban catalogue is unavailable.")}</Problem>
        ) : credits.isError ? (
          <Problem retry={() => void credits.refetch()}>
            {t("人物作品查询失败，请重试。", "Could not load credits. Try again.")}
          </Problem>
        ) : credits.isPending ? (
          <ListSkeleton variant="posters" count={8} label={null} />
        ) : items.length ? (
          <>
            <div className="poster-grid">
              {items.map((work) => (
                <Link
                  key={work.id}
                  className="film-card"
                  to={query("/search", { q: libraryTerm(work.title) })}
                  title={t(`搜索片库：${work.title}`, `Search library: ${work.title}`)}
                >
                  <WorkPoster image={work.image} />
                  <strong dir="auto">{work.title}</strong>
                  {(work.date || work.rating) && (
                    <small>{[work.date, work.rating && `★ ${work.rating}`].filter(Boolean).join(" · ")}</small>
                  )}
                  {work.subtitle && <small dir="auto">{work.subtitle}</small>}
                </Link>
              ))}
            </div>
            {(hasPrevious || hasNext) && (
              <nav className="pagination" aria-label={t("人物作品翻页", "Credit pages")}>
                <Button className="secondary" disabled={!hasPrevious} onPress={() => choosePage(page - 1)}>
                  {t("上一页", "Previous")}
                </Button>
                <span role="status">{t(`第 ${page} 页`, `Page ${page}`)}</span>
                <Button className="secondary" disabled={!hasNext} onPress={() => choosePage(page + 1)}>
                  {t("下一页", "Next")}
                </Button>
              </nav>
            )}
          </>
        ) : (
          <Empty
            title={t("没有找到该身份的相关影视作品", "No film or series credits found")}
            hint={t("请核对姓名，或切换演员、导演身份。", "Check the name or switch the credit role.")}
            action={<Button className="secondary" onPress={() => navigate(-1)}>{t("返回上一页", "Go back")}</Button>}
          />
        )}
      </section>
    </div>
  );
}
