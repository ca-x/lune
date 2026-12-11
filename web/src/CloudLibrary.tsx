import { useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, Folder, Play } from "lucide-react";
import { Link, useSearchParams } from "react-router-dom";
import { ApiError, client, message, query } from "./api";
import { CloudLibraryInstancesSkeleton, cloudLibraryName, type CloudLibraryKind } from "./CloudLibrarySettings";
import { CloudDriveConnections, type CloudInstance } from "./CloudDriveConnections";
import { downloadApi, DownloadAccountChanged } from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import { ListSkeleton } from "./ListSkeleton";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button, Empty, Problem } from "./ui";
import "./cloud-library.css";

type Options = {
  kind: CloudLibraryKind;
  embedded?: boolean;
  availableInstanceIds?: readonly string[];
};
type Location = { id?: string; name: string };
type Item = Location & { folder: boolean; size: number | null };
type Listing = { items: Item[]; next: boolean; nextCursor?: string | null };

function Browser({ kind, user, instance, selector }: { kind: CloudLibraryKind; user: string; instance: string; selector?: ReactNode }) {
  const t = useText();
  const [folder, setFolder] = useState<Location[]>([]);
  const [pages, setPages] = useState<(string | undefined)[]>([undefined]);
  const [file, setFile] = useState<{ name: string; path: string }>();
  const [playError, setPlayError] = useState(false);
  const personal = kind === "dropbox" || kind === "pan123";
  const prefix = `/api/file-library/${kind}`;
  const page = pages.length;
  const cursor = pages[page - 1];
  const path = personal ? folder.at(-1)?.id ?? "" : folder.map(({ name }) => name).join("/");
  const items = useQuery({
    queryKey: ["file-library", user, kind, instance, path, page, cursor],
    queryFn: ({ signal }) => downloadApi<Listing>(user,
      query(`${prefix}/list`, { expectedUser: user, instance, path, page: personal ? undefined : page, cursor }), { signal }),
    retry: personal ? false : undefined,
  });
  function open(nextFolder: Location[], nextPages: (string | undefined)[] = [undefined]) {
    setFolder(nextFolder);
    setPages(nextPages);
    setFile(undefined);
    setPlayError(false);
  }
  const expiredPath = personal && items.error instanceof ApiError && items.error.status === 404 && !!path;
  return (
    <>
      <div className="cloud-library-toolbar">
        {selector}
        <nav className="cloud-library-breadcrumbs" aria-label={t("目录路径", "Folder path")}>
          <Button className="text-action" onPress={() => open([])}>{t("根目录", "Root folder")}</Button>
          {folder.map((part, i) => <Button className="text-action" key={part.id ?? `${i}:${part.name}`} onPress={() => open(folder.slice(0, i + 1))}
            aria-current={i === folder.length - 1 ? "location" : undefined}>{part.name}</Button>)}
        </nav>
      </div>
      {file && <section className="cloud-library-player" aria-label={file.name}>
        <h2 dir="auto">{file.name}</h2>
        <video key={file.path} controls playsInline autoPlay={personal} preload="metadata" aria-label={file.name}
          src={query(`${prefix}/play`, { expectedUser: user, instance, path: file.path })} onError={() => setPlayError(true)} />
        {playError && <Problem>{t("无法播放此文件。请检查影库连接和浏览器支持的格式。", "Could not play this file. Check the library connection and browser format support.")}</Problem>}
      </section>}
      {items.isPending ? <ListSkeleton label={t("正在加载文件…", "Loading files…")} /> : items.isError ? <Problem retry={expiredPath ? undefined : items.refetch}>
        {expiredPath ? t("目录已变更，请返回根目录。", "This folder has changed. Return to the root folder.") : message(items.error)}
      </Problem> : <>
        {!items.data.items.length ? <Empty figure="cloud" title={t("此页没有文件夹或视频", "No folders or videos on this page")} /> :
          <ul className="cloud-library-list" role="list">
            {items.data.items.map((item) => <li key={item.id ?? item.name}>
              <Button className="cloud-library-item" onPress={() => {
                if (item.folder) open([...folder, item]);
                else {
                  const filePath = personal ? item.id : [...folder.map(({ name }) => name), item.name].join("/");
                  if (filePath) { setFile({ name: item.name, path: filePath }); setPlayError(false); }
                }
              }}>
                {item.folder ? <Folder size={19} aria-hidden /> : <Play size={19} aria-hidden />}
                <span dir="auto">{item.name}</span>
                <span className="sr-only">{item.folder ? t("文件夹", "Folder") : t("播放视频", "Play video")}</span>
              </Button>
            </li>)}
          </ul>}
        {(page > 1 || items.data.next) && <nav className="cloud-library-pages" aria-label={t("翻页", "Pagination")}>
          <Button className="secondary" disabled={page === 1} onPress={() => open(folder, pages.slice(0, -1))}>
            <ArrowLeft size={17} aria-hidden />{t("上一页", "Previous")}
          </Button>
          <Button className="secondary" disabled={!items.data.next} onPress={() => open(folder, [...pages, items.data.nextCursor ?? undefined])}>
            {t("下一页", "Next")}<ArrowRight size={17} aria-hidden />
          </Button>
        </nav>}
      </>}
    </>
  );
}

function Library({ kind, user, embedded, availableInstanceIds }: Options & { user: string }) {
  const t = useText();
  const [parameters, setParameters] = useSearchParams();
  const [hostedSelection, selectHosted] = useState("");
  const [revision, resetBrowser] = useState(0);
  const personal = kind === "dropbox" || kind === "pan123";
  const availableOnly = personal && embedded;
  const managesAccounts = personal && !embedded;
  const instanceKey = ["file-library", user, kind, "instances"];
  const directory = useQuery({
    queryKey: availableOnly ? [...instanceKey, "available"] : instanceKey,
    queryFn: ({ signal }) => downloadApi<{ instances: CloudInstance[] }>(user, query(`/api/file-library/${kind}/instances`, {
      expectedUser: user,
      availableOnly: availableOnly ? "true" : undefined,
    }), { signal }),
    staleTime: availableOnly ? 30_000 : undefined,
    retry: personal ? false : undefined,
  });
  const all = directory.data?.instances ?? [];
  const instances = availableOnly && availableInstanceIds ? all.filter(({ id }) => availableInstanceIds.includes(id)) : all;
  const selected = personal ? parameters.get("instance") : hostedSelection;
  const instance = instances.find(({ id }) => id === selected)?.id ?? (personal && selected ? undefined : instances[0]?.id);
  function select(id: string) {
    if (!personal) {
      selectHosted(id);
      return;
    }
    setParameters((current) => {
      const next = new URLSearchParams(current);
      if (id) next.set("instance", id);
      else next.delete("instance");
      return next;
    }, { replace: true });
  }
  async function changed(id: string, action: "save" | "remove") {
    await client.invalidateQueries({ queryKey: ["file-library", user, kind] });
    if (action === "save") select(id);
    else if (id === instance) select("");
    resetBrowser(value => value + 1);
  }
  if (directory.isPending && !managesAccounts) return <CloudLibraryInstancesSkeleton kind={kind} />;
  if (directory.isError) return <Problem retry={directory.refetch}>{message(directory.error)}</Problem>;
  const selector = instances.length > 0 && (!personal || embedded) && <label>{personal ? t("账号", "Account") : t("影库", "Library")}
    <select value={instance ?? ""} onChange={(event) => select(event.target.value)}>
      {!instance && <option value="" disabled>{t("请选择账号", "Select an account")}</option>}
      {instances.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
    </select>
  </label>;
  return (
    <>
      {managesAccounts && <CloudDriveConnections kind={kind} user={user} instances={directory.isPending ? undefined : instances}
        selected={instance} choose={select} changed={changed} />}
      {instance ? <Browser key={`${instance}:${revision}`} kind={kind} user={user} instance={instance} selector={selector} />
        : selector && <div className="cloud-library-toolbar">{selector}</div>}
      {!instance && (!managesAccounts || instances.length > 0) && <Empty figure="cloud" title={selected
        ? t("该账号不可用", "This account is unavailable")
        : t("没有可访问的影库", "No libraries available")} />}
    </>
  );
}

export default function CloudLibrary({ kind, embedded = false, availableInstanceIds }: Options) {
  const t = useText();
  const { permissions, list, user } = usePlugins();
  const changed = useDownloadAccountChanged(user);
  const provider = cloudLibraryName(kind, t);
  return (
    <div className="cloud-library">
      {!embedded && <header className="page-intro"><h1>{t(`${provider} 影库`, `${provider} library`)}</h1></header>}
      {changed ? <DownloadAccountChanged /> : list.isPending ? <CloudLibraryInstancesSkeleton kind={kind} /> : list.isError ? <Problem retry={list.refetch}>{message(list.error)}</Problem>
        : permissions?.enabled.has(kind) ? <Library key={JSON.stringify([user, kind, embedded])} kind={kind} user={user} embedded={embedded}
          availableInstanceIds={availableInstanceIds} />
        : <Empty figure="cloud" title={t("此影库插件尚未启用", "This library plugin is disabled")}
          action={<Link className="text-action" to="/plugins">{t("打开插件", "Open plugins")}</Link>} />}
    </div>
  );
}
