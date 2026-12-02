import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  ArrowDown,
  ArrowUp,
  ChevronLeft,
  ChevronRight,
  Settings2,
} from "lucide-react";
import { Link } from "react-router-dom";
import { api, ApiError, client, message, query, type Session } from "./api";
import { providerListing } from "./providerData";
import { dataRoute, useProviderRoutes } from "./providerRoutes";
import { usePluginEnabled } from "./plugins";
import { useText } from "./preferences";
import { Button, Poster, Problem, Waiting } from "./ui";
import "./home-douban.css";
import IdentityDialog from "./IdentityDialog";
import { useShelfScroll } from "./useShelfScroll";

const groups = {
  movies: {
    zh: "热门电影",
    en: "Popular films",
    kind: "movie",
    category: "热门",
    type: "全部",
  },
  series: {
    zh: "热门剧集",
    en: "Popular series",
    kind: "tv",
    category: "tv",
    type: "tv",
  },
  animation: {
    zh: "热门动漫",
    en: "Popular animation",
    kind: "tv",
    category: "tv",
    type: "tv_animation",
  },
  variety: {
    zh: "热门综艺",
    en: "Popular variety shows",
    kind: "tv",
    category: "show",
    type: "show",
  },
} as const;
type Group = keyof typeof groups;
type Preferences = { sections: Group[]; defaults: Group[] };
const all = Object.keys(groups) as Group[];
const endpoint = "/api/home/douban";
const keyFor = (username: string) => [endpoint, username];
const urlFor = (expectedUser: string) => query(endpoint, { expectedUser });

export function LibrarySections({ douban }: { douban: boolean }) {
  const nas = usePluginEnabled("nas-library") === true;
  const t = useText();
  if (!nas && !douban) return null;
  return (
    <nav
      className="library-destinations"
      aria-label={t("片库分区", "Library sections")}
    >
      <a href="#source-catalog">{t("影视片源", "Video sources")}</a>
      {douban && <a href="#home-douban">{t("豆瓣推荐", "Douban picks")}</a>}
      {nas && <Link to="/nas">{t("局域网媒体库", "NAS library")}</Link>}
    </nav>
  );
}

function Shelf({ id, eager }: { id: Group; eager: boolean }) {
  const t = useText(),
    routes = useProviderRoutes();
  const { choice, key } = dataRoute(routes, "douban");
  const { zh, en, kind, category, type } = groups[id];
  const url = query("/api/douban/categories", { kind, category, type });
  const ref = useRef<HTMLElement>(null);
  const [near, setNear] = useState(false);
  useEffect(() => {
    if (eager || near || !ref.current) return;
    if (typeof IntersectionObserver === "undefined") {
      setNear(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) setNear(true);
      },
      { rootMargin: "180px" },
    );
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [eager, near]);
  const list = useQuery({
    queryKey: [...key, url],
    queryFn: ({ signal }) =>
      providerListing("douban", url, choice, routes.site.doubanData, signal),
    enabled: eager || near,
    staleTime: 120_000,
    retry: false,
  });
  const { rail, edges, move } = useShelfScroll(list.data?.items.length ?? 0);
  const railId = `douban-rail-${id}`;
  return (
    <section className="douban-shelf" ref={ref} aria-labelledby={`shelf-${id}`}>
      <header className="douban-shelf-heading">
        <h3 id={`shelf-${id}`}>{t(zh, en)}</h3>
        {(edges.left || edges.right) && (
          <div className="shelf-tools">
            <button
              type="button"
              className="icon-btn shelf-step"
              aria-controls={railId}
              aria-label={t("向前浏览", "Scroll back")}
              aria-disabled={!edges.left}
              onClick={() => {
                if (edges.left) move(-1);
              }}
            >
              <ChevronLeft size={18} aria-hidden />
            </button>
            <button
              type="button"
              className="icon-btn shelf-step"
              aria-controls={railId}
              aria-label={t("向后浏览", "Scroll forward")}
              aria-disabled={!edges.right}
              onClick={() => {
                if (edges.right) move(1);
              }}
            >
              <ChevronRight size={18} aria-hidden />
            </button>
          </div>
        )}
      </header>
      {list.data?.items.length ? (
        <div className="douban-rail" ref={rail} id={railId}>
          {list.data.items.map((item) => {
            const year = (item.date || item.subtitle)?.match(
              /\b(?:19|20)\d{2}\b/,
            )?.[0];
            return (
              <Link
                className="film-card"
                key={item.id}
                to={query("/play", { title: item.title, year })}
                state={{ autoplay: true }}
              >
                <Poster
                  film={{ poster: item.image || "", title: item.title }}
                  provider="douban"
                />
                <strong>{item.title}</strong>
                <small>
                  {[
                    year,
                    item.rating && `${t("评分", "Rating")} ${item.rating}`,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </small>
              </Link>
            );
          })}
        </div>
      ) : list.isSuccess ? (
        <p>{t("该分类暂无影片", "No titles in this category yet")}</p>
      ) : null}
      {list.isError && (
        <Problem retry={() => void list.refetch()}>
          {t("此分类暂时无法加载。", "This category could not be loaded.")}
        </Problem>
      )}
      {list.isPending && (
        <div className="douban-shelf-pending">
          {(near || eager) && <Waiting />}
        </div>
      )}
    </section>
  );
}

function Editor({
  username,
  initial,
  close,
}: {
  username: string;
  initial: Preferences;
  close: () => void;
}) {
  const t = useText();
  const [selected, setSelected] = useState(initial.sections),
    [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  const ordered = [...selected, ...all.filter((id) => !selected.includes(id))];
  const swap = (i: number, step: number) => {
    const next = [...selected];
    [next[i], next[i + step]] = [next[i + step], next[i]];
    setSelected(next);
  };
  async function save(reset: boolean) {
    setBusy(true);
    setError("");
    try {
      const result = await api<Preferences>(urlFor(username), {
        method: "PUT",
        body: JSON.stringify(reset ? { reset: true } : { sections: selected }),
      });
      if (
        client.getQueryData<Session>(["/api/session"])?.username === username
      ) {
        client.setQueryData(keyFor(username), result);
        close();
      }
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <IdentityDialog
      title={t("首页显示的分类", "Categories on your home page")}
      busy={busy}
      onDismiss={close}
    >
      <fieldset
        className="douban-editor"
        aria-label={t("首页显示的分类", "Categories on your home page")}
        disabled={busy}
      >
        <ol>
          {ordered.map((id, i) => {
            const group = groups[id],
              label = t(group.zh, group.en),
              on = selected.includes(id);
            return (
              <li key={id}>
                <label>
                  <input
                    type="checkbox"
                    checked={on}
                    onChange={() =>
                      setSelected(
                        on
                          ? selected.filter((entry) => entry !== id)
                          : [...selected, id],
                      )
                    }
                  />
                  <span>{label}</span>
                </label>
                {on && (
                  <div className="douban-order">
                    <button
                      type="button"
                      className="icon-btn"
                      disabled={!i}
                      aria-label={t(`上移${label}`, `Move ${label} up`)}
                      onClick={() => swap(i, -1)}
                    >
                      <ArrowUp size={16} aria-hidden />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      disabled={i === selected.length - 1}
                      aria-label={t(`下移${label}`, `Move ${label} down`)}
                      onClick={() => swap(i, 1)}
                    >
                      <ArrowDown size={16} aria-hidden />
                    </button>
                  </div>
                )}
              </li>
            );
          })}
        </ol>
        {error && <Problem>{error}</Problem>}
        <div className="douban-actions">
          <Button className="primary" onPress={() => void save(false)}>
            {t("保存", "Save")}
          </Button>
          <Button className="secondary" onPress={() => void save(true)}>
            {t("恢复站点默认", "Restore site defaults")}
          </Button>
          <Button className="secondary" onPress={close}>
            {t("取消", "Cancel")}
          </Button>
        </div>
      </fieldset>
    </IdentityDialog>
  );
}

export function HomeDouban() {
  const { username } = useProviderRoutes(),
    t = useText();
  const prefs = useQuery({
    queryKey: keyFor(username),
    queryFn: ({ signal }) => api<Preferences>(urlFor(username), { signal }),
    retry: false,
    refetchOnWindowFocus: true,
  });
  const [editing, setEditing] = useState(false);
  const close = () => setEditing(false);
  if (
    prefs.error instanceof ApiError &&
    [401, 403, 409].includes(prefs.error.status)
  )
    return null;
  return (
    <section
      className="library-section home-douban"
      id="home-douban"
      aria-labelledby="home-douban-heading"
    >
      <header className="section-head">
        <h2 id="home-douban-heading">{t("豆瓣推荐", "Douban picks")}</h2>
        {prefs.data && (
          <button
            type="button"
            className="secondary"
            aria-haspopup="dialog"
            onClick={() => setEditing(true)}
          >
            <Settings2 size={16} aria-hidden />
            {t("选择分类", "Choose categories")}
          </button>
        )}
      </header>
      {prefs.isError && (
        <Problem retry={() => void prefs.refetch()}>
          {message(prefs.error)}
        </Problem>
      )}
      {prefs.isPending && <Waiting />}
      {editing && prefs.data && (
        <Editor username={username} initial={prefs.data} close={close} />
      )}
      {prefs.data?.sections.map((id, i) => (
        <Shelf key={id} id={id} eager={i < 2} />
      ))}
      {prefs.data && !prefs.data.sections.length && !editing && (
        <p>{t("尚未选择首页分类。", "No home categories selected.")}</p>
      )}
    </section>
  );
}
