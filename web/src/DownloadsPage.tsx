import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Download, Pencil, Plus, Server, Trash2 } from "lucide-react";
import { Link } from "react-router-dom";
import { ApiError, message, query, useApi, type Session } from "./api";
import {
  downloadApi,
  DownloadAccountChanged,
  notifyDownloadChange,
  useDownloadAction,
} from "./DownloadAction";
import { useDownloadAccountChanged } from "./downloadAccount";
import IdentityDialog from "./IdentityDialog";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button, Problem, Waiting } from "./ui";
import { TaskFeedback } from "./player-tools/OfflinePanel";
import { cancelVideoTask, removeVideoTask, useVideoTasks } from "./player-tools/videoDownloadTasks";

type Instance = {
  id: string;
  revision: string;
  name: string;
  endpoint: string;
  username: string;
  hasPassword: boolean;
  shared: boolean;
  enabled: boolean;
};
type Edit = { mode: "new" } | { mode: "edit" | "remove"; instance: Instance };
const instancesPath = "/api/qbittorrent/instances";
const connectionStatus = {
  testing: ["正在测试连接…", "Testing connection…"],
  connected: ["连接成功。", "Connected successfully."],
  qbt_auth_rejected: [
    "qBittorrent 拒绝了认证。请检查用户名和密码。",
    "qBittorrent rejected the credentials. Check the username and password.",
  ],
  qbt_unreachable: [
    "无法连接 qBittorrent Web UI。请检查地址和网络。",
    "Cannot reach the qBittorrent Web UI. Check the address and network.",
  ],
  qbt_timeout: [
    "连接超时。请检查网络后重试。",
    "The connection timed out. Check the network and try again.",
  ],
  qbt_adapter_unavailable: [
    "下载适配器不可用。请检查服务器上的适配器安装。",
    "Download adapter unavailable. Check the adapter installation on the server.",
  ],
  network: [
    "无法联系 Lune 服务器，请检查网络。",
    "Cannot reach the Lune server. Check your network.",
  ],
  changed: [
    "实例或账号已变更。请关闭此窗口并重新打开。",
    "The instance or account has changed. Close and reopen this dialog.",
  ],
  forbidden: [
    "当前账号没有测试此连接的权限。",
    "Your account does not have permission to test this connection.",
  ],
  failed: [
    "连接测试失败。请检查连接设置。",
    "Connection test failed. Check the connection settings.",
  ],
} as const;
type ConnectionStatus = keyof typeof connectionStatus;
function testFailure(error: unknown): ConnectionStatus {
  if (!(error instanceof ApiError))
    return error instanceof TypeError ? "network" : "failed";
  switch (error.message) {
    case "qbt_auth_rejected":
    case "qbt_unreachable":
    case "qbt_timeout":
    case "qbt_adapter_unavailable":
      return error.message;
  }
  if ([404, 409].includes(error.status)) return "changed";
  if ([401, 403].includes(error.status)) return "forbidden";
  return "failed";
}

function InstanceDialog({
  edit,
  user,
  dismiss,
  saved,
}: {
  edit: Edit;
  user: string;
  dismiss: () => void;
  saved: (name: string) => void;
}) {
  const item = edit.mode === "new" ? undefined : edit.instance,
    t = useText();
  const [name, setName] = useState(item?.name ?? ""),
    [endpoint, setEndpoint] = useState(item?.endpoint ?? "");
  const [username, setUsername] = useState(item?.username ?? ""),
    [secret, setSecret] = useState(""),
    [clear, setClear] = useState(false);
  const [enabled, setEnabled] = useState(item?.enabled ?? true),
    [shared, setShared] = useState(item?.shared ?? false);
  const [error, setError] = useState<unknown>(),
    [pending, setPending] = useState(false),
    locked = useRef(false);
  const secretInput = useRef<HTMLInputElement>(null),
    formRef = useRef<HTMLFormElement>(null);
  const probe = useRef<AbortController | undefined>(undefined);
  const [status, setStatus] = useState<ConnectionStatus>();
  useEffect(() => () => probe.current?.abort(), []);
  function clearCheck() {
    probe.current?.abort();
    probe.current = undefined;
    setStatus(undefined);
  }
  const path = item
    ? `${instancesPath}/${encodeURIComponent(item.id)}`
    : instancesPath;
  const connection = {
    revision: item?.revision,
    endpoint: endpoint.trim(),
    username,
    password: clear ? "" : secret || undefined,
  };
  const moved =
    item && (endpoint.trim() !== item.endpoint || username !== item.username);
  const conflict =
    error instanceof ApiError && [404, 409].includes(error.status);
  function validateConnection(form: HTMLFormElement) {
    const addr = form.elements.namedItem("endpoint") as HTMLInputElement;
    try {
      const url = new URL(endpoint.trim());
      if (
        !["http:", "https:"].includes(url.protocol) ||
        url.username ||
        url.password ||
        url.search ||
        url.hash
      )
        throw new Error();
      addr.setCustomValidity("");
    } catch {
      addr.setCustomValidity(
        t(
          "请输入 HTTP 或 HTTPS 服务地址，用户名和密码请分别填写。",
          "Enter an HTTP or HTTPS base URL. Enter credentials in their own fields.",
        ),
      );
    }
    const credential = form.elements.namedItem("password") as HTMLInputElement;
    credential.setCustomValidity(
      moved && !secret && !clear
        ? t(
            "请重新输入密码，或勾选使用空密码。",
            "Re-enter the password or choose to use an empty password.",
          )
        : "",
    );
    return addr.reportValidity() && credential.reportValidity();
  }
  async function testConnection() {
    if (
      !formRef.current ||
      probe.current ||
      locked.current ||
      !validateConnection(formRef.current)
    )
      return;
    const controller = new AbortController();
    probe.current = controller;
    setStatus("testing");
    try {
      const result = await downloadApi<{ ok: boolean }>(
        user,
        query(`${path}/test`, { expectedUser: user }),
        {
          method: "POST",
          body: JSON.stringify(connection),
          signal: controller.signal,
        },
      );
      if (!controller.signal.aborted)
        setStatus(result.ok === true ? "connected" : "failed");
    } catch (error) {
      if (!controller.signal.aborted) setStatus(testFailure(error));
    } finally {
      if (probe.current === controller) probe.current = undefined;
    }
  }
  async function write(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (locked.current || conflict) return;
    const form = event.currentTarget;
    if (edit.mode !== "remove") {
      const named = form.elements.namedItem("name") as HTMLInputElement;
      named.setCustomValidity(
        name.trim() ? "" : t("请输入实例名称。", "Enter an instance name."),
      );
      if (!named.reportValidity() || !validateConnection(form)) return;
    }
    clearCheck();
    locked.current = true;
    setPending(true);
    setError(undefined);
    try {
      const url = query(path, {
        expectedUser: user,
        revision: edit.mode === "remove" ? item?.revision : undefined,
      });
      const data =
        edit.mode === "remove"
          ? undefined
          : {
              ...connection,
              name: name.trim(),
              enabled,
              shared,
            };
      await downloadApi(user, url, {
        method: edit.mode === "remove" ? "DELETE" : item ? "PUT" : "POST",
        body: JSON.stringify(data),
      });
      notifyDownloadChange();
      saved(name.trim());
    } catch (err) {
      setError(err);
      // A response can be lost after a write. Refresh without replaying it.
      notifyDownloadChange();
    } finally {
      locked.current = false;
      setPending(false);
    }
  }
  const title =
    edit.mode === "new"
      ? t("添加下载实例", "Add download instance")
      : edit.mode === "edit"
        ? t("编辑下载实例", "Edit download instance")
        : t("移除下载实例", "Remove download instance");
  return (
    <IdentityDialog title={title} busy={pending} onDismiss={dismiss}>
      <form
        className="download-editor"
        ref={formRef}
        onChangeCapture={clearCheck}
        onSubmit={write}
        autoComplete="off"
        method="post"
      >
        {edit.mode === "remove" ? (
          <p>
            {t(
              `从 Lune 移除「${name}」？已提交到该实例的任务将继续运行。`,
              `Remove ${name} from Lune? Tasks already sent to this instance will continue.`,
            )}
          </p>
        ) : (
          <>
            <label>
              {t("实例名称", "Instance name")}
              <input
                name="name"
                maxLength={256}
                disabled={pending}
                required
                value={name}
                onChange={(e) => {
                  e.target.setCustomValidity("");
                  setName(e.target.value);
                }}
              />
            </label>
            <label>
              {t("Web UI 地址", "Web UI URL")}
              <input
                name="endpoint"
                maxLength={2048}
                disabled={pending}
                type="url"
                required
                autoComplete="off"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                value={endpoint}
                onChange={(e) => {
                  e.target.setCustomValidity("");
                  secretInput.current?.setCustomValidity("");
                  setEndpoint(e.target.value);
                }}
              />
            </label>
            <label>
              {t("用户名（可选）", "Username (optional)")}
              <input
                name="username"
                maxLength={256}
                disabled={pending}
                autoComplete="off"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                value={username}
                onChange={(e) => {
                  secretInput.current?.setCustomValidity("");
                  setUsername(e.target.value);
                }}
              />
            </label>
            <label>
              {t("密码", "Password")}
              <input
                name="password"
                ref={secretInput}
                type="password"
                autoComplete="new-password"
                value={secret}
                maxLength={4096}
                disabled={pending || clear}
                aria-describedby={item ? "download-secret-hint" : undefined}
                onChange={(e) => {
                  e.target.setCustomValidity("");
                  setSecret(e.target.value);
                }}
              />
            </label>
            {item && (
              <>
                <small id="download-secret-hint">
                  {moved
                    ? t(
                        "地址或用户名已变更。请重新输入密码，或选择使用空密码。",
                        "Address or username changed. Re-enter the password or use an empty password.",
                      )
                    : item.hasPassword
                      ? t(
                          "留空保留已保存的密码。",
                          "Leave blank to keep the saved password.",
                        )
                      : t(
                          "当前实例未保存密码。",
                          "This instance has no saved password.",
                        )}
                </small>
                <label className="download-check">
                  <input
                    type="checkbox"
                    name="clear"
                    disabled={pending}
                    checked={clear}
                    onChange={(e) => {
                      secretInput.current?.setCustomValidity("");
                      setClear(e.target.checked);
                      if (e.target.checked) setSecret("");
                    }}
                  />
                  {t("使用空密码", "Use an empty password")}
                </label>
              </>
            )}
            <label className="download-check">
              <input
                type="checkbox"
                name="enabled"
                disabled={pending}
                checked={enabled}
                onChange={(e) => setEnabled(e.target.checked)}
              />
              {t("启用此实例", "Enable this instance")}
            </label>
            <label className="download-check">
              <input
                type="checkbox"
                name="shared"
                disabled={pending}
                checked={shared}
                onChange={(e) => setShared(e.target.checked)}
              />
              {t("共享给所有登录用户", "Share with all signed-in users")}
            </label>
          </>
        )}
        {edit.mode !== "remove" && (
          <div className="download-test">
            <Button
              type="button"
              className="secondary"
              aria-describedby={status ? "download-test-status" : undefined}
              disabled={pending || status === "testing" || conflict}
              onPress={testConnection}
            >
              {t("测试连接", "Test connection")}
            </Button>
            <p
              id="download-test-status"
              role="status"
              className="download-feedback"
              data-error={
                (status && status !== "testing" && status !== "connected") ||
                undefined
              }
            >
              {status &&
                t(connectionStatus[status][0], connectionStatus[status][1])}
            </p>
          </div>
        )}
        {error != null && (
          <Problem>
            {conflict
              ? t(
                  "实例已变更。请关闭此窗口，查看最新设置后重试。",
                  "This instance has changed. Close this dialog and review the current settings.",
                )
              : message(error)}
          </Problem>
        )}
        <footer>
          <Button
            type="button"
            className="secondary"
            disabled={pending}
            onPress={dismiss}
          >
            {t("取消", "Cancel")}
          </Button>
          <Button
            type="submit"
            className={edit.mode === "remove" ? "identity-danger" : "primary"}
            disabled={pending || conflict}
          >
            {pending
              ? t("处理中…", "Working…")
              : edit.mode === "remove"
                ? t("移除实例", "Remove instance")
                : t("保存实例", "Save instance")}
          </Button>
        </footer>
      </form>
    </IdentityDialog>
  );
}

function InstanceManager({ user }: { user: string }) {
  const t = useText(),
    [edit, setEdit] = useState<Edit>(),
    [result, setResult] = useState<{ name: string; removed: boolean }>();
  const instances = useQuery({
    queryKey: ["download-instances", user],
    queryFn: ({ signal }) =>
      downloadApi<{ instances: Instance[] }>(
        user,
        query(instancesPath, { expectedUser: user }),
        { signal },
      ),
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
    networkMode: "always",
  });
  return (
    <section className="download-section">
      <header>
        <h2>
          <Server size={21} aria-hidden />
          {t("下载实例", "Download instances")}
        </h2>
        <p>
          {t(
            "连接 qBittorrent，管理哪些实例可供其他账号使用。",
            "Connect qBittorrent and choose which instances other accounts can use.",
          )}
        </p>
      </header>
      <div className="download-card">
        {instances.isPending ? (
          <Waiting />
        ) : instances.isError ? (
          <Problem retry={instances.refetch}>
            {message(instances.error)}
          </Problem>
        ) : instances.data.instances.length ? (
          <ul className="download-instances" role="list">
            {instances.data.instances.map((item) => (
              <li key={item.id}>
                <div>
                  <strong>{item.name}</strong>
                  <small>
                    {[
                      item.enabled
                        ? t("已启用", "Enabled")
                        : t("已停用", "Disabled"),
                      item.shared
                        ? t("所有登录用户", "All signed-in users")
                        : t("仅站长", "Owner only"),
                    ].join(" · ")}
                  </small>
                </div>
                <div className="download-instance-actions">
                  <Button
                    className="icon-btn"
                    aria-label={t(`编辑 ${item.name}`, `Edit ${item.name}`)}
                    onPress={() => setEdit({ mode: "edit", instance: item })}
                  >
                    <Pencil size={17} aria-hidden />
                  </Button>
                  <Button
                    className="icon-btn"
                    aria-label={t(`移除 ${item.name}`, `Remove ${item.name}`)}
                    onPress={() => setEdit({ mode: "remove", instance: item })}
                  >
                    <Trash2 size={17} aria-hidden />
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p className="download-hint">
            {t("尚未添加下载实例。", "No download instances configured.")}
          </p>
        )}
        <Button className="secondary" onPress={() => setEdit({ mode: "new" })}>
          <Plus size={16} aria-hidden />
          {t("添加实例", "Add instance")}
        </Button>
        {result && (
          <p className="download-feedback" role="status">
            {result.removed
              ? t(`已移除「${result.name}」。`, `Removed ${result.name}.`)
              : t(`已保存「${result.name}」。`, `Saved ${result.name}.`)}
          </p>
        )}
      </div>
      {edit && (
        <InstanceDialog
          user={user}
          edit={edit}
          dismiss={() => setEdit(undefined)}
          saved={(name) => {
            setResult({ name, removed: edit.mode === "remove" });
            setEdit(undefined);
          }}
        />
      )}
    </section>
  );
}

function DirectDownload({ owner }: { owner: boolean }) {
  const t = useText(),
    action = useDownloadAction("direct"),
    [magnet, setMagnet] = useState("");
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const field = event.currentTarget.elements.namedItem(
      "magnet",
    ) as HTMLTextAreaElement;
    try {
      const value = magnet.trim(),
        link = new URL(value);
      const identifier =
        /^urn:(?:btih:(?:[a-f0-9]{40}|[a-z2-7]{32})|btmh:1220[a-f0-9]{64})$/i;
      if (
        new TextEncoder().encode(value).length > 8192 ||
        /[\u0000-\u001f\u007f-\u009f]/u.test(value) ||
        link.protocol !== "magnet:" ||
        link.pathname !== "" ||
        !!link.host ||
        !link.searchParams.getAll("xt").some((xt) => identifier.test(xt))
      )
        throw new Error();
    } catch {
      field.setCustomValidity(
        t(
          "请粘贴含种子标识的磁力链接。",
          "Paste a magnet link with a torrent identifier.",
        ),
      );
      field.reportValidity();
      return;
    }
    action.start(magnet, () => setMagnet(""));
  }
  return (
    <section className="download-section">
      <header>
        <h2>
          <Download size={21} aria-hidden />
          {t("新建任务", "New task")}
        </h2>
        <p>
          {t(
            "粘贴磁力链接，将任务发送到远程下载实例。",
            "Paste a magnet link to send a task to a remote download instance.",
          )}
        </p>
      </header>
      <div className="download-card">
        {action.discovery.isPending ? (
          <Waiting />
        ) : action.discovery.isError ? (
          <Problem retry={action.discovery.refetch}>
            {message(action.discovery.error)}
          </Problem>
        ) : action.targets.length ? (
          <form onSubmit={submit} method="post">
            <label htmlFor="download-magnet">
              {t("磁力链接", "Magnet link")}
            </label>
            <textarea
              id="download-magnet"
              name="magnet"
              required
              rows={3}
              placeholder="magnet:?xt=…"
              autoComplete="off"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              readOnly={action.busy}
              value={magnet}
              onChange={(e) => {
                e.target.setCustomValidity("");
                setMagnet(e.target.value);
              }}
            />
            <footer>
              {action.targets.length === 1 && (
                <small>
                  {t(
                    `下载到「${action.targets[0].name}」`,
                    `Download to ${action.targets[0].name}`,
                  )}
                </small>
              )}
              <Button type="submit" className="primary" disabled={action.busy}>
                {action.targets.length > 1
                  ? t("选择实例", "Choose instance")
                  : t("提交任务", "Submit task")}
              </Button>
            </footer>
          </form>
        ) : (
          <p className="download-hint">
            {owner
              ? t(
                  "添加并启用下载实例后即可提交任务。",
                  "Add and enable a download instance to submit a task.",
                )
              : t(
                  "暂无可用实例。请联系站长共享下载实例。",
                  "No instances available. Ask the site owner to share a download instance.",
                )}
          </p>
        )}
        {action.controls}
      </div>
    </section>
  );
}

function VideoDownloads({ user }: { user: string }) {
  const t = useText();
  const tasks = useVideoTasks(user);
  const capabilities = useApi<{ download: boolean }>("/api/player-tools/capabilities");
  if (!capabilities.data?.download && !tasks.length) return null;
  return (
    <section id="video-downloads" className="download-card video-downloads" aria-labelledby="video-downloads-heading">
      <h2 id="video-downloads-heading">{t("视频下载任务", "Video downloads")}</h2>
      {tasks.length ? (
        <ul className="download-instances">
          {tasks.map((task) => (
            <li key={task.id}>
              <div><strong>{task.filename}</strong><TaskFeedback task={task} t={t} /></div>
              {task.status === "saving" ? (
                <Button className="secondary" onPress={() => cancelVideoTask(task)}>{t("取消下载", "Cancel download")}</Button>
              ) : task.status !== "finishing" && (
                <Button className="secondary" onPress={() => removeVideoTask(task)}>{t("移除记录", "Remove entry")}</Button>
              )}
            </li>
          ))}
        </ul>
      ) : <p className="download-hint">{t("此标签页暂无视频下载任务。", "No video downloads in this tab yet.")}</p>}
    </section>
  );
}

export default function DownloadsPage() {
  const t = useText(),
    { list, permissions, user } = usePlugins(),
    session = useApi<Session>("/api/session");
  const accountChanged = useDownloadAccountChanged(user);
  const owner =
    session.data?.username === user && session.data.role === "owner";
  return (
    <div className="downloads-page">
      <header className="page-intro">
        <h1>{t("下载", "Downloads")}</h1>
      </header>
      {!accountChanged && user && <VideoDownloads user={user} />}
      {accountChanged ? (
        <DownloadAccountChanged />
      ) : list.isPending ? (
        <Waiting />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{message(list.error)}</Problem>
      ) : !permissions?.enabled.has("qbittorrent") ? (
        <p className="download-hint">
          {t(
            "启用 qBittorrent 插件后即可使用远程下载。",
            "Enable qBittorrent to use remote downloads.",
          )}{" "}
          <Link className="text-action" to="/plugins">
            {t("打开插件", "Open plugins")}
          </Link>
        </p>
      ) : (
        <>
          <DirectDownload owner={owner} />
          {owner && <InstanceManager user={user} />}
        </>
      )}
    </div>
  );
}
