import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { CheckCircle2, Cloud, Folder, HardDrive, Network, Plus, Wifi } from "lucide-react";
import { api, client } from "../api";
import IdentityDialog from "../IdentityDialog";
import { ListSkeleton } from "../ListSkeleton";
import { usePlugins } from "../plugins";
import { useLang, useText } from "../preferences";
import { Empty, Problem } from "../ui";
import {
  sourcePath,
  sourcesPath,
  useNasError,
  useNasRead,
  useNasWrite,
  type Connection,
} from "./api";

function endpoint(kind: Connection["kind"], address: string) {
  try {
    const url = new URL(address);
    if (
      !url.hostname ||
      url.username ||
      url.password ||
      /[?#\\\x00-\x1f]/.test(address)
    )
      return;
    if (kind === "webdav" && /^https?:$/.test(url.protocol)) return url.origin;
    if (
      kind !== "smb" ||
      !/^smb:\/\//i.test(address) ||
      url.protocol !== "smb:"
    )
      return;
    const rawPath = address.replace(/^smb:\/\/[^/]+/i, "");
    const parts = rawPath.split("/").slice(1).map(decodeURIComponent);
    if (
      !parts[0] ||
      parts[0].toUpperCase() === "IPC$" ||
      url.port === "0" ||
      parts.some(
        (p, i) =>
          (!p && i < parts.length - 1) ||
          p === "." ||
          p === ".." ||
          /[/\\:*?<>|"\x00-\x1f]/.test(p),
      )
    )
      return;
    return JSON.stringify([
      url.hostname.toLowerCase(),
      url.port || "445",
      parts[0].replace(/[A-Z]/g, (c) => c.toLowerCase()),
    ]);
  } catch {
    /* The form reports invalid addresses on submit. */
  }
}

function smbLocation(address: string) {
  if (endpoint("smb", address) === undefined) return { share: address, folder: "" };
  const url = new URL(address);
  const [share, ...folders] = url.pathname.slice(1).split("/");
  return {
    share: `smb://${url.host}/${share}`,
    folder: folders.map(decodeURIComponent).join("/").replace(/\/$/, ""),
  };
}

function Editor({
  source,
  close,
  saved,
}: {
  source?: Connection;
  close: () => void;
  saved: (scanId?: string) => void;
}) {
  const t = useText();
  const explain = useNasError();
  const write = useNasWrite();
  const [kind, setKind] = useState(source?.kind ?? "smb");
  const [name, setName] = useState(source?.name ?? "");
  const [location, setLocation] = useState(() => source?.kind === "smb"
    ? smbLocation(source.address)
    : { share: source?.address ?? "", folder: "" });
  const [scanAfter, setScanAfter] = useState(!source);
  const [user, setUser] = useState(source?.username ?? "");
  const [secret, setSecret] = useState("");
  const [clear, setClear] = useState(false);
  const [mode, setMode] = useState<"save" | "test">("save");
  const [invalid, setInvalid] = useState<{ field: string; message: string }>();
  const [tested, setTested] = useState(false);
  const smb = kind === "smb";
  const dav = kind === "webdav";
  const remote = smb || dav;
  const sourceEndpoint = endpoint(kind, location.share.trim());
  const keep = !!(sourceEndpoint && source?.kind === kind && source.hasPassword &&
    endpoint(kind, source.address) === sourceEndpoint && source.username === user.trim());
  const title = source ? t("编辑存储", "Edit storage") : t("添加存储", "Add storage");
  const kinds = [
    { id: "smb", title: "SMB", icon: Network },
    { id: "webdav", title: "WebDAV", icon: Cloud },
    { id: "mount", title: t("挂载目录", "Mount"), icon: HardDrive },
  ] as const;

  function changeKind(next: Connection["kind"]) {
    setKind(next);
    setLocation({ share: "", folder: "" });
    setUser("");
    setSecret("");
    setClear(false);
  }

  async function submit(form: HTMLFormElement, testing: boolean) {
    setTested(false);
    function reject(field: string, message: string) {
      setInvalid({ field, message });
      const control = form.elements.namedItem(field);
      if (control instanceof HTMLInputElement) control.focus();
    }
    const value = location.share.trim();
    const folder = location.folder.replace(/^\/+|\/+$/g, "");
    const path = smb && folder ? `${value.replace(/\/+$/, "")}/${folder.split("/").map(encodeURIComponent).join("/")}` : value;
    if (!value || (remote ? !sourceEndpoint : value.startsWith("/") || value.includes("\\") || value.includes("://") || value.split("/").includes(".."))) {
      reject("address", smb
        ? t("请输入有效的共享地址，例如 smb://nas/Media。", "Enter a valid share address, such as smb://nas/Media.")
        : dav
          ? t("请输入 HTTP 或 HTTPS 目录地址。", "Enter an HTTP or HTTPS directory URL.")
          : t("请输入挂载根目录下的相对路径。", "Enter a path relative to the mount root."));
      return;
    }
    if (smb && !endpoint(kind, path)) {
      reject("folder", t("请输入共享内的相对目录，如 影视/电影。", "Enter a folder inside the share, such as Media/Movies."));
      return;
    }
    if (!name.trim() && !smb) {
      reject("name", t("请输入片库名称。", "Enter a library name."));
      return;
    }
    if (remote && (smb || secret) && !user.trim()) {
      reject("username", t("请输入有读取权限的用户名。", "Enter a username with read access."));
      return;
    }
    if (remote && source?.hasPassword && !keep && !secret && !clear) {
      reject("credential", t("连接信息已更改，请输入新密码或清除旧密码。", "Connection details changed. Enter a new password or clear the old one."));
      return;
    }
    const displayName = name.trim() || smbLocation(path).folder.split("/").pop()
      || decodeURIComponent(new URL(path).pathname.split("/")[1]);
    setInvalid(undefined);
    setMode(testing ? "test" : "save");
    const body = {
      kind,
      name: displayName,
      address: path,
      ...(remote && {
        username: user.trim(),
        ...(clear ? { clearPassword: true } : secret ? { password: secret } : {}),
      }),
    };
    if (testing) {
      setTested(!!await write.submit(`${sourcesPath}/test`, "POST", { ...body, ...(source && { id: source.id }) }));
      return;
    }
    const result = await write.submit<Connection>(
      source ? sourcePath(source.id) : sourcesPath,
      source ? "PUT" : "POST",
      body,
    );
    if (result) saved(scanAfter ? result.id : undefined);
  }

  function invalidProps(field: string, hint?: string) {
    const invalidField = invalid?.field === field;
    return {
      "aria-invalid": invalidField || undefined,
      "aria-describedby": [hint, invalidField && `nas-${field}-error`].filter(Boolean).join(" ") || undefined,
    };
  }
  function fieldError(field: string) {
    return invalid?.field === field && <span className="nas-field-error" id={`nas-${field}-error`} role="alert">{invalid.message}</span>;
  }

  return (
    <IdentityDialog title={title} onDismiss={close} busy={write.pending} className="nas-editor">
      <form className="nas-form" method="post" noValidate
        onSubmit={(event) => { event.preventDefault(); void submit(event.currentTarget, false); }}
        onChange={() => { setTested(false); setInvalid(undefined); write.resetError(); }}>
        <fieldset className="nas-protocol" disabled={write.pending}>
          <legend className="sr-only">{t("连接方式", "Connection type")}</legend>
          <div className="nas-protocol-options">
            {kinds.map(({ id, title, icon: Icon }) => (
              <label key={id}>
                <input className="sr-only" type="radio" name="connection" value={id} checked={kind === id} onChange={() => changeKind(id)} />
                <span><Icon size={19} aria-hidden />{title}</span>
              </label>
            ))}
          </div>
        </fieldset>
        <div className="nas-editor-fields">
          <fieldset className="nas-editor-section" disabled={write.pending}>
            <legend>{t("存储位置", "Storage location")}</legend>
            <div className="nas-editor-field">
              <label htmlFor="nas-edit-address">{smb ? t("SMB 共享地址", "SMB share URL") : dav ? t("WebDAV 目录地址", "WebDAV directory URL") : t("相对目录", "Relative directory")}</label>
              <input id="nas-edit-address" name="address" required type={remote ? "url" : "text"} value={location.share}
                autoCapitalize="none" spellCheck={false} placeholder={smb ? "smb://nas/Media" : dav ? "https://nas.example/Media" : "."}
                onChange={(event) => setLocation({ ...location, share: event.target.value })}
                onBlur={() => {
                  if (!smb || location.folder) return;
                  const normalized = smbLocation(location.share.trim());
                  if (normalized.folder) setLocation(normalized);
                }}
                {...invalidProps("address", "nas-path-help")} />
              {fieldError("address")}
              <span id="nas-path-help" className="nas-field-help">
                {smb ? t("可粘贴包含子目录的完整地址。", "You can paste the full URL with its subfolder.")
                  : dav ? t("输入共享目录的完整 HTTP(S) 地址。", "Enter the full HTTP(S) address of the shared directory.")
                    : t("相对于 LUNE_NAS_ROOT，点号（.）代表根目录。", "Use a path under LUNE_NAS_ROOT, or a dot (.) for the root.")}
              </span>
            </div>
            {smb && (
              <div className="nas-editor-field">
                <label htmlFor="nas-edit-folder">{t("扫描子目录（可选）", "Scan subfolder (optional)")}</label>
                <input id="nas-edit-folder" name="folder" value={location.folder} placeholder={t("影视", "Films")} autoCapitalize="none" spellCheck={false}
                  onChange={(event) => setLocation({ ...location, folder: event.target.value })} {...invalidProps("folder")} />
                {fieldError("folder")}
              </div>
            )}
            <div className="nas-editor-field">
              <label htmlFor="nas-edit-name">{smb ? t("片库名称（可选）", "Library name (optional)") : t("片库名称", "Library name")}</label>
              <input id="nas-edit-name" name="name" required={!smb} value={name} placeholder={smb ? t("默认使用目录名", "Defaults to the folder name") : undefined}
                onChange={(event) => setName(event.target.value)} {...invalidProps("name")} />
              {fieldError("name")}
            </div>
          </fieldset>
          {remote && (
            <fieldset className="nas-editor-section" disabled={write.pending}>
              <legend>{t("访问凭据", "Access credentials")}</legend>
              <div className="nas-editor-field">
                <label htmlFor="nas-edit-user">{smb ? t("SMB 用户名", "SMB username") : t("用户名（可选）", "Username (optional)")}</label>
                <input id="nas-edit-user" name="username" required={smb} value={user} autoComplete="off" autoCapitalize="none" spellCheck={false}
                  onChange={(event) => setUser(event.target.value)} {...invalidProps("username")} />
                {fieldError("username")}
              </div>
              <div className="nas-editor-field">
                <label htmlFor="nas-edit-credential">{t("密码", "Password")}</label>
                <input id="nas-edit-credential" name="credential" type="password" value={secret} autoComplete="new-password" disabled={clear}
                  onChange={(event) => setSecret(event.target.value)} {...invalidProps("credential", source?.hasPassword ? "nas-credential-help" : undefined)} />
                {fieldError("credential")}
                {source?.hasPassword && <span id="nas-credential-help" className="nas-field-help">{keep
                  ? t("留空会保留已保存的密码。", "Leave blank to keep the saved password.")
                  : t("连接信息变更后需要新的访问凭据。", "Updating the connection requires new credentials.")}</span>}
              </div>
              {source?.hasPassword && (
                <label className="nas-check">
                  <input name="clear" type="checkbox" checked={clear} onChange={(event) => {
                    setClear(event.target.checked);
                    setSecret("");
                  }} />
                  {t("清除已保存的密码", "Clear saved password")}
                </label>
              )}
            </fieldset>
          )}
        </div>
        <label className="nas-check nas-editor-scan">
          <input name="scan" type="checkbox" checked={scanAfter} disabled={write.pending} onChange={(event) => setScanAfter(event.target.checked)} />
          {t("保存后扫描片库", "Scan library after saving")}
        </label>
        {!!write.error && <Problem>{explain(write.error)}</Problem>}
        {tested && <p className="nas-test-feedback" role="status"><CheckCircle2 size={17} aria-hidden />{t("连接成功，可以读取目录。", "Connection successful. The folder is readable.")}</p>}
        <footer>
          <button className="secondary nas-test-button" type="button" disabled={write.pending}
            onClick={(event) => { if (event.currentTarget.form) void submit(event.currentTarget.form, true); }}>
            <Wifi size={17} aria-hidden />
            {write.pending && mode === "test" ? t("正在测试…", "Testing…") : t("测试连接", "Test connection")}
          </button>
          <button type="button" className="text-action nas-cancel-button" onClick={close} disabled={write.pending}>{t("取消", "Cancel")}</button>
          <button className="primary" type="submit" disabled={write.pending}>
            {write.pending && mode === "save" ? t("正在保存…", "Saving…")
              : scanAfter ? t("保存并扫描", "Save and scan") : t("保存连接", "Save connection")}
          </button>
        </footer>
      </form>
    </IdentityDialog>
  );
}

type Scan = {
  state: "idle" | "running" | "success" | "failed";
  startedAt: number | null;
  finishedAt: number | null;
  lastError: string | null;
  added: number;
  updated: number;
  removed: number;
  unchanged: number;
};

function ConnectionRow({
  source,
  edit,
  remove,
  initialScan,
}: {
  source: Connection;
  initialScan?: { pending: boolean; error?: unknown };
  edit: () => void;
  remove: () => void;
}) {
  const t = useText(),
    lang = useLang(),
    explain = useNasError(),
    { user } = usePlugins();
  const path = sourcePath(source.id),
    test = useNasWrite(),
    scan = useNasWrite();
  const [tested, setTested] = useState(false);
  const state = useQuery({
    queryKey: ["nas-library", user, "scan", source.id],
    queryFn: ({ signal }) =>
      api<Scan>(`${path}/scan`, { signal, cache: "no-store" }),
    staleTime: 0,
    retry: false,
    refetchInterval: (q) =>
      q.state.data?.state === "running" || scan.pending || initialScan?.pending ? 1500 : false,
  });
  const status = state.data,
    running = initialScan?.pending || scan.pending || status?.state === "running";
  async function index() {
    if (await scan.submit(`${path}/scan`, "POST"))
      void client.invalidateQueries({
        queryKey: ["nas-library", user, "items"],
      });
    await state.refetch();
  }
  return (
    <li className="nas-connection">
      <div className="nas-connection-name">
        <HardDrive aria-hidden size={21} />
        <div>
          <h3 dir="auto">{source.name}</h3>
          <small>
            {source.kind === "mount"
              ? t("服务器挂载目录", "Server mount")
              : source.kind === "smb"
                ? t("SMB 直连", "Direct SMB")
                : "WebDAV"}
          </small>
        </div>
      </div>
      <div className="nas-actions">
        <button
          className="secondary"
          disabled={test.pending || running}
          onClick={async () => {
            setTested(false);
            setTested(!!(await test.submit(`${path}/test`, "POST")));
          }}
        >
          {test.pending
            ? t("正在测试…", "Testing…")
            : t("测试连接", "Test connection")}
        </button>
        <button
          className="secondary"
          disabled={running || test.pending}
          onClick={index}
        >
          {t("扫描文件", "Scan files")}
        </button>
        <button className="text-action" onClick={edit}>
          {t("编辑", "Edit")}
        </button>
        <button className="text-action" onClick={remove}>
          {t("移除", "Remove")}
        </button>
      </div>
      {tested && (
        <p role="status">{t("连接成功。", "Connection successful.")}</p>
      )}
      {!!test.error && <Problem>{explain(test.error)}</Problem>}
      <div role="status" className="nas-scan">
        {running ? (
          t("正在扫描文件…", "Scanning files…")
        ) : status?.state === "success" ? (
          <>
            {t("扫描完成", "Scan complete")}
            {status.finishedAt
              ? ` · ${new Intl.DateTimeFormat(lang, { dateStyle: "short", timeStyle: "short" }).format(status.finishedAt)}`
              : ""}
            <br />
            {t(
              `新增 ${status.added}，更新 ${status.updated}，移除 ${status.removed}，未变 ${status.unchanged}。`,
              `${status.added} added, ${status.updated} updated, ${status.removed} removed, ${status.unchanged} unchanged.`,
            )}
          </>
        ) : status?.state === "failed" ? (
          t(
            "扫描未完成，仍可浏览上次成功扫描的文件。",
            "Scan did not finish. The last successful index is still available.",
          )
        ) : status?.state === "idle" ? (
          t("尚未扫描。", "Not yet scanned.")
        ) : null}
      </div>
      {!!(scan.error || initialScan?.error) && <Problem>{explain(scan.error || initialScan?.error)}</Problem>}
      {state.isError && (
        <Problem retry={state.refetch}>{explain(state.error)}</Problem>
      )}
    </li>
  );
}

export default function Connections() {
  const t = useText(),
    explain = useNasError(),
    { user } = usePlugins();
  const list = useNasRead<{ sources: Connection[] }>(
    "connections",
    sourcesPath,
  );
  const [editor, setEditor] = useState<Connection | "new">(),
    [remove, setRemove] = useState<Connection>();
  const deletion = useNasWrite();
  const [initialScans, setInitialScans] = useState<Record<string, { pending: boolean; error?: unknown }>>({});
  function saved(scanId?: string) {
    if (scanId) {
      setInitialScans((prior) => ({ ...prior, [scanId]: { pending: true } }));
      void api(`${sourcePath(scanId)}/scan`, { method: "POST" }).then(
        () => setInitialScans((prior) => ({ ...prior, [scanId]: { pending: false } })),
        (error: unknown) => setInitialScans((prior) => ({ ...prior, [scanId]: { pending: false, error } })),
      ).finally(() => void client.invalidateQueries({ queryKey: ["nas-library", user] }));
    }
    setRemove(undefined);
    setEditor(undefined);
    const queryKey = ["nas-library", user];
    client.removeQueries({ queryKey, type: "inactive" });
    void client.invalidateQueries({ queryKey });
  }
  return (
    <section className="nas-section">
      <div className="nas-section-head">
        <h2>{t("存储连接", "Storage connections")}</h2>
        <button className="primary" onClick={() => setEditor("new")}>
          <Plus size={16} aria-hidden />
          {t("添加存储", "Add storage")}
        </button>
      </div>
      {list.isPending ? (
        <ListSkeleton variant="cards" label={t("正在加载存储连接…", "Loading storage connections…")} />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{explain(list.error)}</Problem>
      ) : !list.data.sources.length ? (
        <Empty figure="storage"
          title={t("还没有存储连接", "No storage connections yet")}
          hint={t(
            "添加 SMB、WebDAV 或服务器已挂载的目录，然后扫描文件。",
            "Add an SMB share, WebDAV share or mounted folder, then scan it for files.",
          )}
        />
      ) : (
        <ul className="nas-connections">
          {list.data.sources.map((s) => (
            <ConnectionRow
              key={s.id}
              source={s}
              initialScan={initialScans[s.id]}
              edit={() => setEditor(s)}
              remove={() => setRemove(s)}
            />
          ))}
        </ul>
      )}
      {editor && (
        <Editor
          source={editor === "new" ? undefined : editor}
          close={() => setEditor(undefined)}
          saved={saved}
        />
      )}
      {remove && (
        <IdentityDialog
          title={t("移除存储连接？", "Remove storage connection?")}
          busy={deletion.pending}
          onDismiss={() => setRemove(undefined)}
        >
          <div className="nas-form">
            <p dir="auto">
              <Folder size={16} aria-hidden /> {remove.name}
            </p>
            <p>
              {t(
                "此连接的索引和播放链接将失效。存储设备上的文件会保留。",
                "This removes the connection’s index and playback links. Files stay on the storage device.",
              )}
            </p>
            {!!deletion.error && <Problem>{explain(deletion.error)}</Problem>}
            <footer>
              <button
                className="secondary"
                disabled={deletion.pending}
                onClick={() => setRemove(undefined)}
              >
                {t("取消", "Cancel")}
              </button>
              <button
                className="primary"
                disabled={deletion.pending}
                onClick={async () => {
                  if (await deletion.submit(sourcePath(remove.id), "DELETE"))
                    saved();
                }}
              >
                {t("移除连接", "Remove connection")}
              </button>
            </footer>
          </div>
        </IdentityDialog>
      )}
    </section>
  );
}
