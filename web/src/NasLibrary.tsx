import { lazy, Suspense, useEffect, useRef, useState, type FormEvent } from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
import {
  ChevronRight,
  Download,
  FileVideo,
  Folder,
  Music2,
  RefreshCw,
  Search,
  Settings2,
} from "lucide-react";
import { client, query, useApi, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import Media from "./media";
import PlayerStage from "./player-tools/PlayerStage";
import { usePluginEnabled, usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { Empty, Problem, Waiting } from "./ui";
import Connections from "./nas/Connections";
import { useNasError, useNasRead, type Item, type Source } from "./nas/api";
import "./nas.css";

const NasMetadata = lazy(() => import("./NasMetadata"));
const pageSize = 60;
type FolderLink = Pick<Item, "id" | "name">;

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
  const douban = usePluginEnabled("douban-catalog") === true;
  const [details, setDetails] = useState(false);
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
    <IdentityDialog title={item.name} onDismiss={close}>
      <div className="nas-file-view">
        {item.kind === "audio" ? (
          <audio
            ref={audioRef}
            aria-label={item.name}
            controls
            preload="metadata"
          />
        ) : (
          <PlayerStage title={item.name}><Media url={path} title={item.name} /></PlayerStage>
        )}
        <div className="nas-actions">
          <a className="secondary" href={path} download={item.name}>
            <Download size={16} aria-hidden />
            {t("下载原文件", "Download file")}
          </a>
          {douban && item.kind === "video" && (
            <button
              className="secondary"
              aria-expanded={details}
              onClick={() => setDetails(!details)}
            >
              {t("豆瓣资料", "Douban metadata")}
            </button>
          )}
        </div>
        {douban && details && item.kind === "video" && (
          <Suspense fallback={<Waiting />}>
            <NasMetadata item={item} owner={owner} onMatchChanged={changed} />
          </Suspense>
        )}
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
  const trail: FolderLink[] =
    sourceId && location.state?.nasSource === sourceId
      ? (location.state.nasTrail ?? [])
      : [];
  const [opened, setOpened] = useState<Item>();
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
              {t("管理连接", "Manage connections")}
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
  const visibleItem = opened?.sourceId === source.id && !list.isError
    ? list.data ? list.data.items.find(item => item.id === opened.id) : opened
    : undefined;
  return (
    <>
      <div className="nas-toolbar">
        <label>
          {t("存储来源", "Storage source")}
          <select value={source.id} onChange={(e) => go(e.target.value, [])}>
            {sources.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
        <form onSubmit={search} role="search">
          <label>
            <span>{t("在此来源中搜索", "Search this source")}</span>
            <input
              key={`${source.id}:${term}`}
              type="search"
              name="q"
              defaultValue={term}
              maxLength={160}
            />
          </label>
          <button
            className="secondary"
            aria-label={t("搜索文件", "Search files")}
          >
            <Search size={18} aria-hidden />
          </button>
        </form>
      </div>
      <div className="nas-section-head">
        <nav className="nas-crumbs" aria-label={t("文件目录", "Folder path")}>
          <button
            type="button"
            onClick={() => go(source.id, [])}
            aria-current={!parent && !term ? "page" : undefined}
          >
            {source.name}
          </button>
          {trail.map((f, i) => (
            <span key={f.id}>
              <ChevronRight size={14} aria-hidden />
              <button
                type="button"
                onClick={() => go(source.id, trail.slice(0, i + 1))}
                aria-current={parent === f.id ? "page" : undefined}
              >
                {f.name}
              </button>
            </span>
          ))}
          {parent && !trail.length && (
            <span>
              <ChevronRight size={14} aria-hidden />
              {t("当前目录", "Current folder")}
            </span>
          )}
          {term && (
            <span>
              <ChevronRight size={14} aria-hidden />
              {t("搜索结果", "Search results")}
            </span>
          )}
        </nav>
        <button
          className="icon-btn"
          disabled={list.isFetching}
          aria-label={t("刷新文件", "Refresh files")}
          onClick={() => void list.refetch()}
        >
          <RefreshCw size={16} />
        </button>
      </div>
      {list.isPending ? (
        <ListSkeleton label={t("正在加载文件…", "Loading files…")} />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{explain(list.error)}</Problem>
      ) : (
        <>
          {list.data.items.length ? (
            <ul className="nas-files">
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
                      onClick={() =>
                        folder
                          ? go(source.id, [
                              ...(term ? [] : trail),
                              { id: item.id, name: item.name },
                            ])
                          : setOpened(item)
                      }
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
                        "可在「管理连接」中扫描存储来源。",
                        "Scan the source in Manage connections to update the index.",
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
    <Files sources={sources.data.sources} owner={owner} />
  );
}

export default function NasLibrary() {
  const t = useText(),
    enabled = usePluginEnabled("nas-library"),
    { list, user } = usePlugins();
  const session = useApi<Session>("/api/session"),
    [params] = useSearchParams();
  const owner =
    session.data?.username === user && session.data.role === "owner";
  const settings = params.get("section") === "connections" && owner;
  useEffect(() => {
    if (enabled !== true)
      client.removeQueries({ queryKey: ["nas-library", user] });
  }, [enabled, user]);
  return (
    <section className="nas-page">
      <header className="page-intro">
        <div>
          <h1>{t("NAS 片库", "NAS library")}</h1>
        </div>
        {enabled && owner && (
          <Link
            className="secondary"
            to={settings ? "/nas" : "?section=connections"}
          >
            {settings ? (
              <Folder size={16} aria-hidden />
            ) : (
              <Settings2 size={16} aria-hidden />
            )}
            {settings
              ? t("浏览文件", "Browse files")
              : t("管理连接", "Manage connections")}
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
