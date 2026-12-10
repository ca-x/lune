import { useEffect, useRef, useState, type FormEvent } from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
import {
  ChevronLeft,
  ChevronRight,
  Download,
  FileVideo,
  Folder,
  LayoutGrid,
  List,
  Music2,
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
import NasVideo from "./nas/Video";
import Poster from "./nas/Poster";
import { useNasError, useNasRead, type Item, type Source } from "./nas/api";
import "./nas.css";

const pageSize = 60;
type LibraryView = "list" | "posters";

function FileView({
  item,
  owner,
  close,
  changed,
}: {
  item: Item;
  owner: boolean;
  close: () => void;
  changed: () => void;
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
        {item.kind === "audio" ? (
          <audio
            ref={audioRef}
            aria-label={item.name}
            controls
            preload="metadata"
          />
        ) : (
          <NasVideo item={item} owner={owner} path={path} changed={changed} />
        )}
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
  const [params, navigate] = useSearchParams(),
    location = useLocation();
  const sourceId = params.get("source") ?? sources[0]?.id;
  const source = sources.find((s) => s.id === sourceId);
  const parent = params.get("parent") || "",
    term = params.get("q") || "";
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
  const [view, setView] = useState<LibraryView>(() => {
    try {
      return window.localStorage.getItem(preferenceKey) === "list" ? "list" : "posters";
    } catch {
      return "posters";
    }
  });
  function changeView(value: LibraryView) {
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
    });
  const list = useNasRead<{ items: Item[]; total: number }>(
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
    q = "",
    start = 0,
    parentId = folders.at(-1)?.id,
  ) {
    const next = new URLSearchParams({ source: id });
    if (parentId && !q) next.set("parent", parentId);
    if (q) next.set("q", q);
    if (start) next.set("offset", String(start));
    setOpened(undefined);
    navigate(next, { state: { nasSource: id, nasTrail: folders } });
  }
  function search(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (source)
      go(
        source.id,
        [],
        String(new FormData(event.currentTarget).get("q") || "").trim(),
      );
  }
  if (!sources.length)
    return (
      <Empty
        title={t("还没有存储连接", "No storage connections yet")}
        hint={
          owner
            ? t(
                "添加连接并扫描后，即可浏览 NAS 中的文件。",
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
      <Empty
        title={t("此来源不可用", "Source unavailable")}
        action={
          <Link className="text-action" to="/nas">
            {t("返回片库", "Back to library")}
          </Link>
        }
      />
    );
  function openItem(item: Item) {
    if (!source) return;
    if (item.kind === "folder") go(source.id, [...(term ? [] : trail), { id: item.id, name: item.name }]);
    else setOpened(item);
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
          <select value={source.id} onChange={(e) => go(e.target.value, [])}>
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
        <div className="nas-view-switch" role="group" aria-label={t("片库视图", "Library view")}>
          <button type="button" aria-pressed={view === "posters"} aria-label={t("海报墙", "Poster wall")} title={t("海报墙", "Poster wall")} onClick={() => changeView("posters")}>
            <LayoutGrid size={18} aria-hidden />
          </button>
          <button type="button" aria-pressed={view === "list"} aria-label={t("文件列表", "File list")} title={t("文件列表", "File list")} onClick={() => changeView("list")}>
            <List size={18} aria-hidden />
          </button>
        </div>
      </div>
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
      <div className="nas-browse-layout">
        <DirectoryTree key={source.id} source={source} trail={trail} parent={parent} searching={!!term} navigate={(folders) => go(source.id, folders)} />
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
                    {list.data.items.map((item) => <Poster key={item.id} item={item} scrape={douban} open={() => openItem(item)} />)}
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
                            {folder
                              ? t("文件夹", "Folder")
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
                <Empty
                  title={
                    term
                      ? t("没有找到文件", "No files found")
                      : t("目录为空", "This folder is empty")
                  }
                  hint={
                    term
                      ? t(
                          "试试文件名的一部分。",
                          "Try searching for part of a filename.",
                        )
                      : owner
                        ? t(
                            "可在「片库设置」中扫描存储来源。",
                            "Scan the source in Library settings to update the index.",
                          )
                        : undefined
                  }
                />
              )}
              {(offset > 0 || offset + pageSize < list.data.total) && (
                <div className="nas-pages">
                  <button
                    className="secondary"
                    disabled={!offset}
                    onClick={() =>
                      go(
                        source.id,
                        trail,
                        term,
                        Math.max(0, offset - pageSize),
                        parent,
                      )
                    }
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
                      go(source.id, trail, term, offset + pageSize, parent)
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
          owner={owner}
          close={() => setOpened(undefined)}
          changed={() => {
            void client.invalidateQueries({
              queryKey: ["nas-library", user, "items"],
            });
          }}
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
          <h1>{settings ? t("片库设置", "Library settings") : t("NAS 片库", "NAS library")}</h1>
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
          <ListSkeleton label={t("正在加载 NAS 片库…", "Loading NAS library…")} />
        )
      ) : !enabled ? (
        <Empty
          title={t("NAS 片库未启用", "NAS library is off")}
          hint={t(
            "在插件页启用后即可浏览。",
            "Enable the NAS library in Plugins to browse files.",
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
