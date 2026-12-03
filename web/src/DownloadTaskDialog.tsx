import { useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, Folder } from "lucide-react";
import { query } from "./api";
import { downloadApi, type useDownloadAction } from "./DownloadAction";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";

type DirectAction = ReturnType<typeof useDownloadAction>;
type Directories = { supported: false } | { supported?: true; root: string; directories: string[]; next: boolean };
const topic = /^urn:(?:btih:(?:[a-f0-9]{40}|[a-z2-7]{32})|btmh:1220[a-f0-9]{64})$/i;

export default function DownloadTaskDialog({ user, action, dismiss, dispatched }: {
  user: string; action: DirectAction; dismiss: () => void; dispatched: () => void;
}) {
  const t = useText();
  const [magnet, setMagnet] = useState("");
  const [title, setTitle] = useState<string>();
  const [selected, select] = useState("");
  const [folder, setFolder] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const field = useRef<HTMLTextAreaElement>(null);
  const preview = useRef<HTMLHeadingElement>(null);
  const reviewing = title !== undefined;
  const target = action.targets.find((row) => row.key === selected);
  const path = folder.join("/");
  const directories = useQuery({
    queryKey: ["download-directories", user, target?.provider, target?.instance, path, page],
    enabled: reviewing && target?.browseDirectories === true && !action.accountChanged,
    staleTime: 0,
    queryFn: ({ signal }) => downloadApi<Directories>(user,
      query(`/api/downloads/${encodeURIComponent(target!.provider)}/directories`, { expectedUser: user, instance: target!.instance, path, page }), { signal }),
  });
  const folders = directories.data?.supported === false ? undefined : directories.data;
  const browseable = target?.browseDirectories && directories.data?.supported !== false;
  const destinationReady = !!target && (!target.browseDirectories || directories.isSuccess && !directories.isFetching);
  useLayoutEffect(() => {
    if (reviewing) preview.current?.focus();
    else field.current?.focus();
  }, [reviewing]);

  function browse(next: string[]) {
    setFolder(next);
    setPage(1);
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (reviewing) {
      if (target && destinationReady
        && action.submitTo(magnet.trim(), target.key, folders && path ? path : undefined)) dispatched();
      return;
    }
    const value = magnet.trim();
    try {
      const link = new URL(value);
      if (new TextEncoder().encode(value).length > 8192 || /[\u0000-\u001f\u007f-\u009f]/u.test(value)
        || link.protocol !== "magnet:" || link.pathname || link.host || !link.searchParams.getAll("xt").some((xt) => topic.test(xt))) throw new Error();
      const name = link.searchParams.get("dn")?.replace(/[\u0000-\u001f\u007f-\u009f]/gu, "").trim().slice(0, 160);
      select(action.targets.length === 1 ? action.targets[0].key : "");
      setTitle(name || t("磁力下载", "Magnet download"));
    } catch {
      field.current?.setCustomValidity(t("请粘贴含种子标识的磁力链接。", "Paste a magnet link with a torrent identifier."));
      field.current?.reportValidity();
    }
  }

  return <IdentityDialog title={t("新建下载任务", "New download task")} onDismiss={dismiss}>
    <form method="post" className="download-editor" onSubmit={submit}>
      {!reviewing ? <label>{t("磁力链接", "Magnet link")}
        <textarea ref={field} id="download-magnet" name="magnet" placeholder="magnet:?xt=…" value={magnet}
          required rows={4} autoComplete="off" spellCheck={false} autoCapitalize="none" onChange={(event) => {
            event.target.setCustomValidity("");
            setMagnet(event.target.value);
          }} />
      </label> : <>
        <h3 ref={preview} tabIndex={-1} className="download-preview-title">{t("确认下载", "Review download")}</h3>
        <p className="download-preview-item"><strong dir="auto">{title}</strong><small>{t("磁力链接", "Magnet link")}</small></p>
        {action.targets.length >= 6 ? <label>{t("下载实例", "Download instance")}
          <select value={target?.key ?? ""} onChange={(event) => { select(event.target.value); browse([]); }}>
            <option value="">{t("请选择实例", "Choose an instance")}</option>
            {action.targets.map((row) => <option key={row.key} value={row.key}>{row.name} · {row.engine}</option>)}
          </select>
        </label> : action.targets.length > 1 || action.targets.length === 1 && !target ? <fieldset className="download-choice-list">
          <legend>{t("下载实例", "Download instance")}</legend>
          {action.targets.map((row) => <label key={row.key}>
            <input type="radio" name="target" value={row.key} checked={row.key === selected} onChange={() => { select(row.key); browse([]); }} />
            <span>{row.name}<small>{row.engine}</small></span>
          </label>)}
        </fieldset> : target && <p>{t(`下载到「${target.name}」`, `Download to ${target.name}`)}</p>}
        {!target && !action.targets.length && <Problem>{t("下载实例已不可用。", "No download instance is available.")}</Problem>}
        {target && (browseable ? <section className="download-folder-picker" aria-label={t("远程目录", "Remote folder")}>
          <header>
            <strong>{t("远程目录", "Remote folder")}</strong>
            <Button type="button" className="text-action" disabled={!folder.length} onPress={() => browse(folder.slice(0, -1))}>
              <ArrowLeft size={16} aria-hidden />{t("上一级", "Up a folder")}
            </Button>
          </header>
          {directories.isPending ? <ListSkeleton count={3} label={t("正在加载远程目录…", "Loading remote folders…")} />
            : directories.isError ? <Problem retry={directories.refetch}>{t("无法读取该实例的目录。", "Could not read folders from this instance.")}</Problem> : folders && <>
            <p className="download-folder-current" role="status" dir="auto">{path ? `${folders.root.replace(/\/$/, "")}/${path}` : folders.root}</p>
            {folders.directories.length ? <ul role="list">
              {folders.directories.map((name) => <li key={name}>
                <Button type="button" className="text-action" onPress={() => browse([...folder, name])}><Folder size={16} aria-hidden /><span dir="auto">{name}</span><ArrowRight size={15} aria-hidden /></Button>
              </li>)}
            </ul> : <p className="download-hint">{t("当前目录没有子目录。", "This folder has no subfolders.")}</p>}
            {(page > 1 || folders.next) && <footer>
              <Button type="button" className="text-action" disabled={page === 1} onPress={() => setPage(page - 1)}>{t("上一页", "Previous")}</Button>
              <Button type="button" className="text-action" disabled={!folders.next} onPress={() => setPage(page + 1)}>{t("下一页", "Next")}</Button>
            </footer>}
          </>}
        </section> : <p className="download-hint">{t("保存到实例的默认目录。", "Saves to the instance’s default folder.")}</p>)}
      </>}
      <footer className="download-dialog-actions">
        <Button type="button" className="secondary" onPress={reviewing ? () => { setTitle(undefined); browse([]); } : dismiss}>
          {reviewing ? t("返回", "Back") : t("取消", "Cancel")}
        </Button>
        <Button type="submit" className="primary" disabled={action.busy || reviewing && !destinationReady}>
          {reviewing ? t("提交任务", "Submit task") : t("下一步", "Continue")}
        </Button>
      </footer>
    </form>
  </IdentityDialog>;
}
