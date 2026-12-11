import { useEffect, useRef, useState, type FormEvent } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import {
  ChevronLeft,
  ChevronRight,
  Download,
  FileVideo,
  Folder,
  LayoutGrid,
  List,
  Music2,
  PanelLeft,
  RefreshCw,
  Search,
  Settings,
  X,
} from "lucide-react";
import { client, query, useApi, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { usePluginEnabled, usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { Empty, Problem } from "./ui";
import Connections from "./nas/Connections";
import DirectoryTree, { type FolderLink } from "./nas/DirectoryTree";
import BrowseFilters, { defaultSelection, filterParams, readSelection, type Selection } from "./nas/BrowseFilters";
import { nasPlaybackHref, nasPlaybackState } from "./nas/playbackLink";
import Poster from "./nas/Poster";
import { useNasError, useNasRead, type Item, type Source } from "./nas/api";
import "./nas.css";

const pageSize = 60;
type LibraryView = "list" | "posters";

function posterEntry(item: Item): Item {
  if (!item.series) return item;
  const { id, title } = item.series;
  return { ...item, id, name: title, kind: "folder", size: null };
}

function FileView({
  item,
  close,
}: {
  item: Item;
  close: () => void;
}) {
  const t = useText();
  const audioRef = useRef<HTMLAudioElement>(null);
  const path = query(`/api/nas/items/${encodeURIComponent(item.id)}/stream`, {
    source: item.sourceId,
  });
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio) return;
    audio.src = path;
    return () => { audio.pause(); audio.removeAttribute('src'); audio.load(); };
  }, [path]);
  return (
    <IdentityDialog title={item.displayTitle || item.name} onDismiss={close}>
      <div className="nas-file-view">
        <audio ref={audioRef} aria-label={item.name} controls preload="metadata" />
        <div className="nas-actions">
          <a className="secondary" href={path} download={item.name}>
            <Download size={16} aria-hidden />
            {t("下载原文件", "Download file")}
          </a>
        </div>
      </div>
    </IdentityDialog>
  );
}

function Files({ sources, owner }: { sources: Source[]; owner: boolean }) {
  const t = useText(),
    lang = useLang(),
    explain = useNasError(),
    { user } = usePlugins();
  const [params, navigate] = useSearchParams();
  const location = useLocation();
  const navigateTo = useNavigate();
  const sourceId = params.get("source") ?? sources[0]?.id;
  const source = sources.find((s) => s.id === sourceId);
  const parent = params.get("parent") || "",
    term = params.get("q") || "";
  const selected = readSelection(params);
  const filtered = selected.kind !== "all" || !!selected.decade;
  const rawOffset = Number(params.get("offset") || 0);
  const offset =
    Number.isSafeInteger(rawOffset) && rawOffset >= 0 ? rawOffset : 0;
  const savedTrail: FolderLink[] =
    sourceId && location.state?.nasSource === sourceId && Array.isArray(location.state?.nasTrail)
      ? location.state.nasTrail : [];
  const restored = useNasRead<{ trail: FolderLink[] }>("items", source && parent && savedTrail.at(-1)?.id !== parent
    ? query(`/api/nas/items/${encodeURIComponent(parent)}/path`, { source: source.id })
    : "");
  const trail = savedTrail.at(-1)?.id === parent ? savedTrail : restored.data?.trail ?? [];
  const [opened, setOpened] = useState<Item>();
  const preferenceKey = `lune.nas.view.${user || "guest"}`;
  const directoryKey = `lune.nas.directory.${user || "guest"}`;
  const [directoryVisible, setDirectoryVisible] = useState(() => {
    try { return window.localStorage.getItem(directoryKey) === "true"; }
    catch { return false; }
  });
  function toggleDirectory() {
    const next = !directoryVisible;
    setDirectoryVisible(next);
    try { window.localStorage.setItem(directoryKey, String(next)); } catch { /* The session still keeps the selection. */ }
  }
  const [view, setView] = useState<LibraryView>(() => {
    try {
      return window.localStorage.getItem(preferenceKey) === "list" ? "list" : "posters";
    } catch {
      return "posters";
    }
  });
  function changeView(value: LibraryView) {
    if (value === view) return;
    if (source && offset) go(source.id, trail, { q: term, parentId: parent });
    setView(value);
    try { window.localStorage.setItem(preferenceKey, value); } catch { /* The session still keeps the selection. */ }
  }
  const douban = usePluginEnabled("douban-catalog") === true;
  const path =
    source &&
    query("/api/nas/items", {
      source: source.id,
      parent: term ? undefined : parent,
      q: term,
      offset,
      limit: pageSize,
      grouped: view === "posters" ? "true" : undefined,
      ...filterParams(selected),
    });
  const list = useNasRead<{ items: Item[]; total: number; decades: number[] }>(
    "items",
    path || "",
    douban,
  );
  const sizes = new Intl.NumberFormat(lang, { maximumFractionDigits: 1 });
  function fileSize(bytes: number) {
    const i = Math.min(
      4,
      Math.floor(Math.log(Math.max(bytes, 1)) / Math.log(1024)),
    );
    return `${sizes.format(bytes / 1024 ** i)} ${["B", "KiB", "MiB", "GiB", "TiB"][i]}`;
  }
  function go(
    id: string,
    folders: FolderLink[],
    { q = "", start = 0, parentId = folders.at(-1)?.id, selection = selected }: {
      q?: string;
      start?: number;
      parentId?: string;
      selection?: Selection;
    } = {},
  ) {
    const next = new URLSearchParams({ source: id });
    if (parentId && !q) next.set("parent", parentId);
    if (q) next.set("q", q);
    if (start) next.set("offset", String(start));
    for (const [key, value] of Object.entries(filterParams(selection))) {
      if (value) next.set(key, value);
    }
    setOpened(undefined);
    navigate(next, { state: { nasSource: id, nasTrail: folders } });
  }
  function search(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (source)
      go(
        source.id,
        [],
        { q: String(new FormData(event.currentTarget).get("q") || "").trim() },
      );
  }
  if (!sources.length)
    return (
      <Empty figure="storage"
        title={t("还没有存储连接", "No storage connections yet")}
        hint={
          owner
            ? t(
                "添加连接并扫描后，即可浏览本地片库。",
                "Add a connection and scan it to browse your files.",
              )
            : t(
                "站长添加并扫描存储连接后，文件会显示在这里。",
                "Files appear here after the site owner connects and scans storage.",
              )
        }
        action={
          owner && (
            <Link className="text-action" to="?section=connections">
              {t("添加存储", "Add storage")}
            </Link>
          )
        }
      />
    );
  if (!source)
    return (
      <Empty figure="storage"
        title={t("此来源不可用", "Source unavailable")}
        action={
          <Link className="text-action" to="/nas">
            {t("返回片库", "Back to library")}
          </Link>
        }
      />
    );
  function openItem(item: Item) {
    if (item.kind === "video" || (view === "posters" && item.series)) {
      void navigateTo(nasPlaybackHref(item), { state: nasPlaybackState(location) });
    } else if (item.kind === "folder") {
      const visitingChild = !term && ((item.parentId || "") === parent) && (!parent || trail.length > 0);
      const folders = visitingChild ? [...trail, { id: item.id, name: item.name }] : [];
      go(item.sourceId, folders, { parentId: item.id });
    } else {
      setOpened(item);
    }
  }
  const visibleItem = opened?.sourceId === source.id && !list.isError
    ? list.data ? list.data.items.find(item => item.id === opened.id) : opened
    : undefined;
  return (
    <>
      <div className="nas-toolbar">
        <label className="nas-source-select">
          <span className="sr-only">{t("存储来源", "Storage source")}</span>
          <Folder size={18} aria-hidden />
          <select value={source.id} onChange={(e) => go(e.target.value, [], { selection: defaultSelection })}>
            {sources.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
        </label>
        <div role="search">
          <form onSubmit={search}>
            <button className="nas-search-action" aria-label={t("搜索文件", "Search files")}>
              <Search size={18} aria-hidden />
            </button>
            <input
              key={`${source.id}:${term}`}
              aria-label={t("在此来源中搜索", "Search this source")}
              type="search"
              name="q"
              placeholder={t("搜索此来源的文件", "Search files in this source")}
              defaultValue={term}
              maxLength={160}
            />
            {term && <button className="nas-search-action" type="button" aria-label={t("清除搜索", "Clear search")} onClick={() => go(source.id, [])}><X size={18} aria-hidden /></button>}
          </form>
        </div>
        <div className="nas-toolbar-actions">
        <button className="nas-directory-button" type="button" aria-pressed={directoryVisible}
          aria-label={t("目录树", "Directory tree")} title={t("目录树", "Directory tree")} onClick={toggleDirectory}>
          <PanelLeft size={18} aria-hidden />
        </button>
        <div className="nas-view-switch" role="group" aria-label={t("片库视图", "Library view")}>
          <button type="button" aria-pressed={view === "posters"} aria-label={t("海报墙", "Poster wall")} title={t("海报墙", "Poster wall")} onClick={() => changeView("posters")}>
            <LayoutGrid size={18} aria-hidden />
          </button>
          <button type="button" aria-pressed={view === "list"} aria-label={t("文件列表", "File list")} title={t("文件列表", "File list")} onClick={() => changeView("list")}>
            <List size={18} aria-hidden />
          </button>
        </div>
        </div>
      </div>
      <BrowseFilters selected={selected} decades={list.data?.decades ?? []}
        change={(selection) => go(source.id, trail, { q: term, parentId: parent, selection })} />
      <div className="nas-section-head nas-library-path">
        <nav className="nas-crumbs" aria-label={t("文件目录", "Folder path")}>
          {parent && <button type="button" className="nas-path-back" aria-label={t("上一级目录", "Parent folder")} title={t("上一级目录", "Parent folder")} onClick={() => go(source.id, trail.slice(0, -1))}><ChevronLeft size={18} aria-hidden /></button>}
          <button type="button" onClick={() => go(source.id, [])} aria-current={!parent && !term ? "page" : undefined}>{source.name}</button>
          {trail.map((f, i) => (
            <span key={f.id}>
              <ChevronRight size={14} aria-hidden />
              <button type="button" onClick={() => go(source.id, trail.slice(0, i + 1))} aria-current={parent === f.id ? "page" : undefined}>{f.name}</button>
            </span>
          ))}
          {parent && !trail.length && <span><ChevronRight size={14} aria-hidden />{t("当前目录", "Current folder")}</span>}
          {term && <span><ChevronRight size={14} aria-hidden />{t("搜索结果", "Search results")}</span>}
        </nav>
        {list.data && <span className="nas-entry-count">{t(`${list.data.total} 项`, `${list.data.total} ${list.data.total === 1 ? "item" : "items"}`)}</span>}
        <button className="icon-btn nas-refresh" disabled={list.isFetching} aria-label={t("刷新文件", "Refresh files")} title={t("刷新文件", "Refresh files")} onClick={() => void list.refetch()}><RefreshCw size={18} aria-hidden /></button>
      </div>
      <div className="nas-browse-layout" data-directory={directoryVisible || undefined}>
        {directoryVisible && <DirectoryTree key={source.id} source={source} trail={trail} parent={parent} searching={!!term} navigate={(folders) => go(source.id, folders)} />}
        <div className="nas-browse-content">
          {list.isPending ? (
            <ListSkeleton variant={view === "posters" ? "posters" : "rows"} className={view === "posters" ? "nas-poster-grid" : undefined} label={t("正在加载文件…", "Loading files…")} />
          ) : list.isError ? (
            <Problem retry={list.refetch}>{explain(list.error)}</Problem>
          ) : (
            <>
              {list.data.items.length ? (
                view === "posters" ? (
                  <ul className="nas-poster-grid">
                    {list.data.items.map((row) => {
                      const item = posterEntry(row);
                      return <Poster key={item.id} item={item} scrape={douban} open={() => openItem(item)} />;
                    })}
                  </ul>
                ) : <ul className="nas-files">
                  {list.data.items.map((item) => {
                    const folder = item.kind === "folder",
                      Icon = folder
                        ? Folder
                        : item.kind === "audio"
                          ? Music2
                          : FileVideo;
                    return (
                      <li key={item.id}>
                        <button
                          type="button"
                          onClick={() => openItem(item)}
                        >
                          <span className="nas-file-icon">
                            <Icon size={22} aria-hidden />
                          </span>
                          <span className="nas-file-name" dir="auto">
                            {item.name}
                          </span>
                          <span className="nas-file-info">
                            {item.kind === "folder" && item.series
                              ? t(`${item.series.count} 集`, `${item.series.count} episodes`)
                              : folder ? t("文件夹", "Folder")
                              : item.size == null
                                ? t("文件", "File")
                                : fileSize(item.size)}
                          </span>
                          <ChevronRight size={15} aria-hidden />
                        </button>
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <Empty figure="storage"
                  title={
                    term || filtered
                      ? t("没有匹配的条目", "No matching items")
                      : t("目录为空", "This folder is empty")
                  }
                  hint={
                    term || filtered
                      ? t("试试其他筛选条件或关键词。", "Try a different filter or search term.")
                      : owner
                        ? t(
                            "可在「片库设置」中扫描存储来源。",
                            "Scan the source in Library settings to update the index.",
                          )
                        : undefined
                  }
                  action={filtered && <button type="button" className="text-action"
                    onClick={() => go(source.id, trail, { q: term, parentId: parent, selection: { ...selected, kind: "all", decade: "" } })}>
                    {t("清除筛选", "Clear filters")}
                  </button>}
                />
              )}
              {(offset > 0 || offset + pageSize < list.data.total) && (
                <div className="nas-pages">
                  <button
                    className="secondary"
                    disabled={!offset}
                    onClick={() => go(source.id, trail, { q: term, start: Math.max(0, offset - pageSize), parentId: parent })}
                  >
                    {t("上一页", "Previous")}
                  </button>
                  <span>
                    {Math.floor(offset / pageSize) + 1} /{" "}
                    {Math.max(1, Math.ceil(list.data.total / pageSize))}
                  </span>
                  <button
                    className="secondary"
                    disabled={offset + pageSize >= list.data.total}
                    onClick={() =>
                      go(source.id, trail, { q: term, start: offset + pageSize, parentId: parent })
                    }
                  >
                    {t("下一页", "Next")}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      </div>
      {visibleItem && (
        <FileView
          key={visibleItem.id}
          item={visibleItem}
          close={() => setOpened(undefined)}
        />
      )}
    </>
  );
}

function Library({ owner }: { owner: boolean }) {
  const { user } = usePlugins();
  const t = useText(),
    sources = useNasRead<{ sources: Source[] }>(
      "sources",
      "/api/nas/sources",
    ),
    explain = useNasError();
  return sources.isPending ? (
    <ListSkeleton label={t("正在加载存储来源…", "Loading storage sources…")} />
  ) : sources.isError ? (
    <Problem retry={sources.refetch}>{explain(sources.error)}</Problem>
  ) : (
    <Files key={user} sources={sources.data.sources} owner={owner} />
  );
}

export default function NasLibrary() {
  const t = useText(),
    enabled = usePluginEnabled("nas-library"),
    { list, user } = usePlugins();
  const session = useApi<Session>("/api/session");
  const [params] = useSearchParams();
  const location = useLocation();
  const owner =
    session.data?.username === user && session.data.role === "owner";
  const settings = params.get("section") === "connections" && owner;
  const settingsLink = new URLSearchParams(params);
  if (settings) settingsLink.delete("section");
  else settingsLink.set("section", "connections");
  useEffect(() => {
    if (enabled !== true)
      client.removeQueries({ queryKey: ["nas-library", user] });
  }, [enabled, user]);
  return (
    <section className="nas-page">
      <header className="page-intro">
        <div>
          <h1>{settings ? t("片库设置", "Library settings") : t("本地片库", "Local library")}</h1>
        </div>
        {enabled && owner && (
          <Link
            className="secondary"
            to={{ pathname: "/nas", search: settingsLink.toString() }}
            state={location.state}
          >
            {settings ? (
              <Folder size={16} aria-hidden />
            ) : (
              <Settings size={17} aria-hidden />
            )}
            {settings
              ? t("返回片库", "Back to library")
              : t("片库设置", "Library settings")}
          </Link>
        )}
      </header>
      {enabled === undefined ? (
        list.isError ? (
          <Problem retry={list.refetch}>
            {t("无法确认插件状态。", "Could not confirm plugin access.")}
          </Problem>
        ) : (
          <ListSkeleton label={t("正在加载 本地片库…", "Loading local library…")} />
        )
      ) : !enabled ? (
        <Empty figure="storage"
          title={t("本地片库未启用", "Local library is off")}
          hint={t(
            "在插件页启用后即可浏览。",
            "Enable the local library in Plugins to browse files.",
          )}
          action={
            <Link className="text-action" to="/plugins">
              {t("打开插件页", "Open plugins")}
            </Link>
          }
        />
      ) : settings ? (
        <Connections />
      ) : (
        <Library owner={owner} />
      )}
    </section>
  );
}
