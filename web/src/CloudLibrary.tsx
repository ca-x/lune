import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, Folder, Play } from "lucide-react";
import { Link } from "react-router-dom";
import { message, query } from "./api";
import { cloudLibraryName, type CloudLibraryKind } from "./CloudLibrarySettings";
import { downloadApi, DownloadAccountChanged } from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button, Empty, Problem, Waiting } from "./ui";
import "./cloud-library.css";

type Instance = { id: string; name: string };
type Item = { name: string; folder: boolean; size: number | null };

function Library({ kind, user }: { kind: CloudLibraryKind; user: string }) {
  const t = useText();
  const [selected, select] = useState("");
  const [folder, setFolder] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const [file, setFile] = useState<{ name: string; path: string }>();
  const [playError, setPlayError] = useState(false);
  const prefix = `/api/file-library/${kind}`;
  const directory = useQuery({
    queryKey: ["file-library", user, kind, "instances"],
    queryFn: ({ signal }) => downloadApi<{ instances: Instance[] }>(user, query(`${prefix}/instances`, { expectedUser: user }), { signal }),
  });
  const instances = directory.data?.instances ?? [];
  const instance = (selected ? instances.find(({ id }) => id === selected)?.id : undefined) ?? instances[0]?.id;
  const path = folder.join("/");
  const items = useQuery({
    queryKey: ["file-library", user, kind, instance, path, page],
    enabled: !!instance,
    queryFn: ({ signal }) => downloadApi<{ items: Item[]; next: boolean }>(user,
      query(`${prefix}/list`, { expectedUser: user, instance, path, page }), { signal }),
  });
  function open(next: string[], page = 1) {
    setFolder(next);
    setPage(page);
    setFile(undefined);
    setPlayError(false);
  }
  if (directory.isPending) return <Waiting />;
  if (directory.isError) return <Problem retry={directory.refetch}>{message(directory.error)}</Problem>;
  if (!instance) return <Empty title={t("没有可访问的影库", "No libraries available")} />;
  return (
    <>
      <div className="cloud-library-toolbar">
        <label>{t("影库", "Library")}
          <select value={instance} onChange={(event) => { select(event.target.value); open([]); }}>
            {instances.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select>
        </label>
        <nav aria-label={t("目录路径", "Folder path")}>
          <Button className="text-action" onPress={() => open([])}>{t("根目录", "Root folder")}</Button>
          {folder.map((part, i) => <Button className="text-action" key={`${i}:${part}`} onPress={() => open(folder.slice(0, i + 1))}
            aria-current={i === folder.length - 1 ? "location" : undefined}>{part}</Button>)}
        </nav>
      </div>
      {file && <section className="cloud-library-player" aria-label={file.name}>
        <h2 dir="auto">{file.name}</h2>
        <video key={file.path} controls playsInline preload="metadata" aria-label={file.name}
          src={query(`${prefix}/play`, { expectedUser: user, instance, path: file.path })} onError={() => setPlayError(true)} />
        {playError && <Problem>{t("无法播放此文件。请检查影库连接和浏览器支持的格式。", "Could not play this file. Check the library connection and browser format support.")}</Problem>}
      </section>}
      {items.isPending ? <Waiting /> : items.isError ? <Problem retry={items.refetch}>{message(items.error)}</Problem> : <>
        {!items.data.items.length ? <Empty title={t("此页没有文件夹或视频", "No folders or videos on this page")} /> :
          <ul className="cloud-library-list" role="list">
            {items.data.items.map((item) => <li key={item.name}>
              <Button className="cloud-library-item" onPress={() => {
                const parts = [...folder, item.name];
                if (item.folder) open(parts);
                else { setFile({ name: item.name, path: parts.join("/") }); setPlayError(false); }
              }}>
                {item.folder ? <Folder size={19} aria-hidden /> : <Play size={19} aria-hidden />}
                <span dir="auto">{item.name}</span>
                <span className="sr-only">{item.folder ? t("文件夹", "Folder") : t("播放视频", "Play video")}</span>
              </Button>
            </li>)}
          </ul>}
        {(page > 1 || items.data.next) && <nav className="cloud-library-pages" aria-label={t("翻页", "Pagination")}>
          <Button className="secondary" disabled={page === 1} onPress={() => open(folder, page - 1)}><ArrowLeft size={17} aria-hidden />{t("上一页", "Previous")}</Button>
          <Button className="secondary" disabled={!items.data.next} onPress={() => open(folder, page + 1)}>{t("下一页", "Next")}<ArrowRight size={17} aria-hidden /></Button>
        </nav>}
      </>}
    </>
  );
}

export default function CloudLibrary({ kind }: { kind: CloudLibraryKind }) {
  const t = useText();
  const { permissions, list, user } = usePlugins();
  const changed = useDownloadAccountChanged(user);
  return (
    <div className="cloud-library">
      <header className="page-intro"><h1>{t(`${cloudLibraryName(kind, t)} 影库`, `${cloudLibraryName(kind, t)} library`)}</h1></header>
      {changed ? <DownloadAccountChanged /> : list.isPending ? <Waiting /> : list.isError ? <Problem retry={list.refetch}>{message(list.error)}</Problem>
        : permissions?.enabled.has(kind) ? <Library key={JSON.stringify([user, kind])} kind={kind} user={user} />
        : <Empty title={t("此影库插件尚未启用", "This library plugin is disabled")}
          action={<Link className="text-action" to="/plugins">{t("打开插件", "Open plugins")}</Link>} />}
    </div>
  );
}
