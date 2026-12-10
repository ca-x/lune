import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, Settings2 } from "lucide-react";
import { Link, useNavigationType } from "react-router-dom";
import { api, ApiError, client, message, query, type Session } from "./api";
import { DoubanCard, doubanShelves as groups, shelfSearchPath, useDoubanShelf, type DoubanShelf as Group } from "./doubanShelves";
import { useProviderRoutes } from "./providerRoutes";
import { HomeSectionChoices } from "./HomeSectionChoices";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import "./home-douban.css";
import IdentityDialog from "./IdentityDialog";
import MediaSteps from "./MediaSteps";
import { useShelfScroll } from "./useShelfScroll";
import { pageScrollElement, scrollPage } from "./pageScroll";

type Preferences = { sections: Group[]; defaults: Group[] };
type ShelfPosition = { user: string; id: Group; scroll: number; left?: number };
const all = Object.keys(groups) as Group[];
const endpoint = "/api/home/douban";
const keyFor = (username: string) => [endpoint, username];
const urlFor = (expectedUser: string) => query(endpoint, { expectedUser });

function Shelf({ id, eager }: { id: Group; eager: boolean }) {
  const t = useText();
  const { username } = useProviderRoutes();
  const navigation = useNavigationType();
  const position = navigation === "POP" ? window.history.state?.homeShelf as ShelfPosition | undefined : undefined;
  const returning = position?.user === username && position.id === id ? position : undefined;
  const { zh, en } = groups[id];
  const ref = useRef<HTMLElement>(null);
  const more = useRef<HTMLAnchorElement>(null);
  const restored = useRef(false);
  const [near, setNear] = useState(!!returning);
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
  const list = useDoubanShelf(groups[id], eager || near);
  const items = list.data?.items;
  const { rail, edges, move } = useShelfScroll(items?.length ?? 0);
  const railId = `douban-rail-${id}`;
  useLayoutEffect(() => {
    if (!returning || restored.current || !more.current || (returning.left !== undefined && list.isPending)) return;
    restored.current = true;
    if (rail.current && returning.left !== undefined) rail.current.scrollLeft = returning.left;
    more.current.focus({ preventScroll: true });
    scrollPage(returning.scroll);
    more.current.scrollIntoView({ block: "nearest", behavior: "instant" });
  }, [returning, list.isPending, rail]);
  function remember(event: MouseEvent<HTMLAnchorElement>) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const homeShelf: ShelfPosition = { user: username, id, scroll: pageScrollElement().scrollTop, left: rail.current?.scrollLeft };
    // Keep the router's entry intact so both its back action and a browser reload can restore the shelf.
    window.history.replaceState({ ...window.history.state, homeShelf }, "");
  }
  return (
    <section className="douban-shelf" ref={ref} aria-labelledby={`shelf-${id}`}>
      <header className="douban-shelf-heading">
        <h3 id={`shelf-${id}`}>{t(zh, en)}</h3>
        <Link className="douban-shelf-more" to={shelfSearchPath(id)} state={{ fromHomeShelf: true }}
          aria-label={t(`查看更多${zh}`, `See more ${en.toLowerCase()}`)} ref={more} onClick={remember}>
          {t("查看更多", "See more")}
          <ChevronRight size={17} aria-hidden />
        </Link>
      </header>
      {items?.length ? (
        <div className="media-shelf douban-media-shelf">
          {(edges.left || edges.right) && (
            <MediaSteps controls={railId} label={t(zh, en)} previous={edges.left} next={edges.right} move={move} />
          )}
          <div className="douban-rail" ref={rail} id={railId}>
            {items.map((item) => <DoubanCard item={item} key={item.id} />)}
          </div>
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
        <div className="douban-media-shelf">
          <ListSkeleton variant="posters" className="douban-rail" label={near || eager ? undefined : null} />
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
        <HomeSectionChoices
          items={all}
          selected={selected}
          label={(id) => t(groups[id].zh, groups[id].en)}
          change={setSelected}
        />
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
      {prefs.isPending && <div className="douban-media-shelf"><ListSkeleton variant="posters" className="douban-rail" /></div>}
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
