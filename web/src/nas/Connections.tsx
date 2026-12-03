import { useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Folder, HardDrive, Plus } from "lucide-react";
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

function Editor({
  source,
  close,
  saved,
}: {
  source?: Connection;
  close: () => void;
  saved: () => void;
}) {
  const t = useText(),
    explain = useNasError(),
    write = useNasWrite();
  const [kind, setKind] = useState(source?.kind ?? "mount");
  const [name, setName] = useState(source?.name ?? "");
  const [address, setAddress] = useState(source?.address ?? "");
  const [user, setUser] = useState(source?.username ?? "");
  const [secret, setSecret] = useState(""),
    [clear, setClear] = useState(false);
  const [invalid, setInvalid] = useState("");
  const [feedback, setFeedback] = useState("");
  const dav = kind === "webdav",
    smb = kind === "smb",
    remote = dav || smb;
  const keep =
    remote &&
    source?.kind === kind &&
    source.hasPassword &&
    !!endpoint(kind, source.address) &&
    endpoint(kind, source.address) === endpoint(kind, address.trim()) &&
    source.username === user.trim();
  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setFeedback("");
    const testing =
      ((event.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null)
        ?.value === "test";
    const path = address.trim();
    if (!name.trim() || !path) {
      setInvalid(t("请输入名称和地址。", "Enter a name and an address."));
      return;
    }
    if (
      remote
        ? !endpoint(kind, path)
        : path.startsWith("/") ||
          path.includes("\\") ||
          path.includes("://") ||
          path.split("/").includes("..")
    ) {
      setInvalid(
        smb
          ? t(
              "请输入 smb://服务器/共享名，可附加子目录。凭据请填写在下方。",
              "Enter smb://host/share with an optional subfolder. Enter credentials below.",
            )
          : dav
            ? t(
                "请输入 HTTP 或 HTTPS 目录地址，凭据请填写在下方。",
                "Enter an HTTP or HTTPS directory URL. Enter credentials below.",
              )
            : t(
                "请输入挂载根目录下的相对路径。",
                "Enter a path relative to the mount root.",
              ),
      );
      return;
    }
    if (smb && !user.trim()) {
      setInvalid(
        t(
          "请输入有共享读取权限的 SMB 用户名。",
          "Enter an SMB username with read access to this share.",
        ),
      );
      return;
    }
    if (remote && secret && !user.trim()) {
      setInvalid(
        t("输入密码时也需要用户名。", "Enter a username with the password."),
      );
      return;
    }
    if (remote && source?.hasPassword && !keep && !secret && !clear) {
      setInvalid(
        t(
          "服务器、共享或用户名已变更，请重新输入密码或勾选清除密码。",
          "The server, share or username has changed. Enter a new password or select “Clear saved password”.",
        ),
      );
      return;
    }
    setInvalid("");
    const body = {
      kind,
      name: name.trim(),
      address: path,
      ...(remote
        ? {
            username: user.trim(),
            ...(clear
              ? { clearPassword: true }
              : secret
                ? { password: secret }
                : {}),
          }
        : {}),
    };
    if (testing) {
      if (
        await write.submit(`${sourcesPath}/test`, "POST", {
          ...body,
          id: source?.id,
        })
      )
        setFeedback(
          t(
            "目录可读取，尚未保存。",
            "Directory is readable. Changes are unsaved.",
          ),
        );
      return;
    }
    if (
      await write.submit(
        source ? sourcePath(source.id) : sourcesPath,
        source ? "PUT" : "POST",
        body,
      )
    )
      saved();
  }
  return (
    <IdentityDialog
      title={
        source
          ? t("编辑连接", "Edit connection")
          : t("添加连接", "Add connection")
      }
      onDismiss={close}
      busy={write.pending}
    >
      <form
        className="nas-form"
        onChange={() => {
          setFeedback("");
          setInvalid("");
          write.resetError();
        }}
        onSubmit={save}
      >
        <fieldset disabled={write.pending}>
          <label>
            {t("显示名称", "Display name")}
            <input
              required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <label>
            {t("连接方式", "Connection type")}
            <select
              value={kind}
              onChange={(e) => {
                setKind(e.target.value as Connection["kind"]);
                setAddress("");
                setSecret("");
                setUser("");
                setClear(false);
                setInvalid("");
              }}
            >
              <option value="mount">
                {t("挂载目录（SMB / NFS）", "Mounted folder (SMB / NFS)")}
              </option>
              <option value="smb">{t("SMB 直连", "Direct SMB")}</option>
              <option value="webdav">WebDAV</option>
            </select>
          </label>
          <label>
            {smb
              ? t("SMB 共享地址", "SMB share URL")
              : dav
                ? t("WebDAV 目录地址", "WebDAV directory URL")
                : t("相对目录", "Relative directory")}
            <input
              required
              type={remote ? "url" : "text"}
              value={address}
              autoCapitalize="none"
              spellCheck={false}
              onChange={(e) => setAddress(e.target.value)}
              aria-describedby="nas-path-help"
            />
          </label>
          <p id="nas-path-help">
            {smb
              ? t(
                  "填写 smb://服务器/共享名/子目录。公共共享也需填写有读取权限的 NAS 账号，密码按服务器要求填写。",
                  "Use smb://host/share/subfolder. Enter a NAS account with read access, including for public shares. Provide a password if the server requires one.",
                )
              : dav
                ? t(
                    "填写共享目录的完整 HTTP(S) 地址。",
                    "Enter the full HTTP(S) address of the shared directory.",
                  )
                : t(
                    "先在服务器挂载 SMB 或 NFS 共享，填写 LUNE_NAS_ROOT 下的目录。点号（.）代表根目录。",
                    "Mount the SMB or NFS share on the server first. Enter a directory under LUNE_NAS_ROOT, or a dot (.) for the root.",
                  )}
          </p>
          {remote && (
            <>
              <label>
                {smb
                  ? t("SMB 用户名", "SMB username")
                  : t("用户名（可选）", "Username (optional)")}
                <input
                  required={smb}
                  value={user}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  onChange={(e) => setUser(e.target.value)}
                />
              </label>
              <label>
                {t("密码", "Password")}
                <input
                  type="password"
                  value={secret}
                  autoComplete="new-password"
                  disabled={clear}
                  onChange={(e) => setSecret(e.target.value)}
                />
              </label>
              {source?.hasPassword && (
                <>
                  <p>
                    {keep
                      ? t(
                          "留空保留已保存的密码。",
                          "Leave blank to keep the saved password.",
                        )
                      : t(
                          "更换服务器或用户名后需要新的凭据。",
                          "Changing the server or username requires new credentials.",
                        )}
                  </p>
                  <label className="nas-check">
                    <input
                      type="checkbox"
                      checked={clear}
                      onChange={(e) => {
                        setClear(e.target.checked);
                        setSecret("");
                      }}
                    />
                    {t("清除已保存的密码", "Clear saved password")}
                  </label>
                </>
              )}
            </>
          )}
        </fieldset>
        {invalid && <Problem>{invalid}</Problem>}
        {!!write.error && <Problem>{explain(write.error)}</Problem>}
        {feedback && <p role="status">{feedback}</p>}
        <footer>
          <button
            type="button"
            className="secondary"
            onClick={close}
            disabled={write.pending}
          >
            {t("取消", "Cancel")}
          </button>
          <button
            className="secondary"
            type="submit"
            value="test"
            disabled={write.pending}
          >
            {t("测试草稿连接", "Test draft connection")}
          </button>
          <button className="primary" type="submit" disabled={write.pending}>
            {write.pending
              ? t("正在处理…", "Working…")
              : t("保存连接", "Save connection")}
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
}: {
  source: Connection;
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
      q.state.data?.state === "running" || scan.pending ? 1500 : false,
  });
  const status = state.data,
    running = scan.pending || status?.state === "running";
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
            setTested(await test.submit(`${path}/test`, "POST"));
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
      {!!scan.error && <Problem>{explain(scan.error)}</Problem>}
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
  function saved() {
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
          {t("添加连接", "Add connection")}
        </button>
      </div>
      {list.isPending ? (
        <ListSkeleton variant="cards" label={t("正在加载存储连接…", "Loading storage connections…")} />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{explain(list.error)}</Problem>
      ) : !list.data.sources.length ? (
        <Empty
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
