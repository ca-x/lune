import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, ApiError, client, query, type Session } from "./api";
import { isChangedDownloadAccount, recordDownloadAccountChange, useDownloadAccountChanged } from "./downloadAccount";
import IdentityDialog from "./IdentityDialog";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button } from "./ui";
import "./downloads.css";

type Origin = "direct" | "resource-search";
type Provider = {
  id: string;
  name: string;
  accepts: string[];
  instances: { id: string; name: string; browseDirectories?: boolean }[];
};
export type DownloadTarget = {
  key: string;
  provider: string;
  engine: string;
  instance: string;
  name: string;
  browseDirectories?: boolean;
};
type Task = { magnet: string; submitted?: () => void; directory?: string };
const deliveryErrors = {
  unavailable: [
    "下载实例已变更或无法访问。请重新选择。",
    "This instance has changed or is unavailable. Choose a destination again.",
  ],
  invalid: [
    "磁力链接无效，请检查链接中的种子标识。",
    "Invalid magnet link. Check its torrent identifier.",
  ],
  failed: [
    "下载服务拒绝了此任务。",
    "The download service declined this task.",
  ],
  qbt_auth_rejected: [
    "qBittorrent 拒绝了认证。请联系站长检查凭据。",
    "qBittorrent rejected the credentials. Ask the site owner to check them.",
  ],
  qbt_unreachable: [
    "无法连接下载实例，请检查服务地址和网络。",
    "Cannot reach the download instance. Check the service address and network.",
  ],
  qbt_timeout: [
    "下载实例连接超时。",
    "The connection to the download instance timed out.",
  ],
  qbt_adapter_unavailable: [
    "下载适配器不可用。",
    "Download adapter unavailable.",
  ],
} as const;
type Feedback = {
  kind: "sent" | "sending" | "uncertain" | keyof typeof deliveryErrors;
  name?: string;
};
const syncKey = "lune.download-instances.changed";
const channel =
  typeof BroadcastChannel === "undefined"
    ? undefined
    : new BroadcastChannel(syncKey);

function refreshInstances() {
  const user = client.getQueryData<Session>(["/api/session"])?.username;
  if (!user) return;
  for (const group of ["download-providers", "download-instances", "download-history", "download-directories"]) {
    const queryKey = [group, user];
    void client.cancelQueries({ queryKey }).then(() => client.invalidateQueries({ queryKey }));
  }
}
// Sharing applies site-wide; send only a change notice. Each tab reads its own grants.
channel?.addEventListener("message", refreshInstances);
window.addEventListener("storage", (event) => {
  if (event.key === syncKey && event.newValue) refreshInstances();
});
export function notifyDownloadChange() {
  refreshInstances();
  if (channel) channel.postMessage(true);
  else
    try {
      localStorage.setItem(syncKey, "1");
      localStorage.removeItem(syncKey);
    } catch {
      /* Discovery also refreshes when the page regains focus. */
    }
}

export async function downloadApi<T>(
  user: string,
  url: string,
  options: RequestInit = {},
) {
  try {
    return await api<T>(url, options);
  } catch (error) {
    if (isChangedDownloadAccount(error)) recordDownloadAccountChange(user);
    throw error;
  }
}
export function DownloadAccountChanged() {
  const t = useText();
  return (
    <div className="notice problem download-account-change" role="alert">
      <span>
        {t(
          "登录账号已变更。请刷新以载入当前账号。",
          "The signed-in account has changed. Reload to continue with the current account.",
        )}
      </span>
      <Button
        type="button"
        className="secondary"
        onPress={() => window.location.reload()}
      >
        {t("立即刷新", "Reload now")}
      </Button>
    </div>
  );
}

export function useDownloadAction(origin: Origin) {
  const { user, permissions, list } = usePlugins(),
    t = useText();
  const accountChanged = useDownloadAccountChanged(user);
  const enabled =
    !accountChanged &&
    (origin === "direct"
      ? list.data?.plugins.some((plugin) => plugin.enabled && plugin.downloadManager)
      : permissions?.enabled.has("resource-search")) === true;
  const discovery = useQuery({
    queryKey: ["download-providers", user, origin],
    queryFn: ({ signal }) =>
      downloadApi<{ providers: Provider[] }>(
        user,
        query("/api/downloads/providers", {
          expectedUser: user,
          origin: origin === "direct" ? undefined : origin,
        }),
        { signal },
      ),
    enabled,
    refetchOnWindowFocus: "always",
    refetchOnMount: "always",
    networkMode: "always",
  });
  const targets: DownloadTarget[] =
    enabled && discovery.isSuccess
      ? discovery.data.providers
          .filter(
            (p) =>
              p.accepts.includes("magnet") &&
              list.data?.plugins.find((plugin) => plugin.id === p.id)
                ?.enabled !== false,
          )
          .flatMap((p) =>
            p.instances.map((i) => ({
              key: JSON.stringify([p.id, i.id]),
              provider: p.id,
              engine: p.name,
              instance: i.id,
              name: i.name,
              browseDirectories: i.browseDirectories,
            })),
          )
      : [];
  const [task, setTask] = useState<Task>(),
    [selection, setSelection] = useState("");
  const [feedback, setFeedback] = useState<Feedback>(),
    sending = useRef(false);
  const busy = feedback?.kind === "sending";
  useEffect(() => {
    if (accountChanged) {
      setTask(undefined);
      setSelection("");
      setFeedback(undefined);
    }
  }, [accountChanged]);
  const selected = targets.find((target) => target.key === selection);
  async function send(request: Task, target: DownloadTarget) {
    if (sending.current) return;
    sending.current = true;
    setTask(undefined);
    setFeedback({ kind: "sending", name: target.name });
    try {
      const result = await downloadApi<{ status: string }>(
        user,
        query("/api/downloads/tasks", { expectedUser: user }),
        {
          method: "POST",
          body: JSON.stringify({
            provider: target.provider,
            instance: target.instance,
            magnet: request.magnet,
            origin,
            directory: request.directory,
          }),
        },
      );
      if (result.status !== "submitted") throw new SyntaxError();
      setFeedback({ kind: "sent", name: target.name });
      notifyDownloadChange();
      request.submitted?.();
    } catch (error) {
      if (isChangedDownloadAccount(error)) return;
      const status = error instanceof ApiError ? error.status : 0;
      const code = error instanceof ApiError ? error.message : "";
      const kind = Object.hasOwn(deliveryErrors, code)
        ? (code as keyof typeof deliveryErrors)
        : code === "qbt_submission_rejected"
          ? "failed"
          : [401, 403, 404, 409].includes(status)
            ? "unavailable"
            : status === 400
              ? "invalid"
              : status > 0 && status < 500
                ? "failed"
                : "uncertain";
      setFeedback({ kind, name: target.name });
      notifyDownloadChange();
    } finally {
      sending.current = false;
    }
  }
  function start(magnet: string, submitted?: () => void) {
    if (sending.current || task || !targets.length) return;
    const request = { magnet: magnet.trim(), submitted };
    if (targets.length === 1) {
      void send(request, targets[0]);
      return;
    }
    setFeedback(undefined);
    setSelection("");
    setTask(request);
  }
  function submitTo(magnet: string, targetKey: string, directory?: string) {
    if (origin !== "direct" || task || sending.current) return false;
    const target = targets.find((candidate) => candidate.key === targetKey);
    if (!target || (directory !== undefined && !target.browseDirectories)) return false;
    void send({ magnet, directory }, target);
    return true;
  }
  const status = feedback?.kind,
    name = feedback?.name;
  const announcement =
    status === "sent"
      ? t(`已提交到「${name}」。`, `Submitted to ${name}.`)
      : status === "sending"
        ? t(`正在提交到「${name}」…`, `Submitting to ${name}…`)
        : status === "uncertain"
          ? t(
              `未能确认提交结果。请先在「${name}」中查看任务。`,
              `Submission could not be confirmed. Check ${name} before trying again.`,
            )
          : status
            ? t(deliveryErrors[status][0], deliveryErrors[status][1])
            : "";
  const controls = accountChanged ? (
    <DownloadAccountChanged />
  ) : (
    <>
      {announcement && (
        <p
          className="download-feedback"
          data-error={(status !== "sent" && status !== "sending") || undefined}
          role="status"
        >
          {announcement}
        </p>
      )}
      {task && enabled && (
        <IdentityDialog
          title={t("选择下载实例", "Choose a download instance")}
          onDismiss={() => setTask(undefined)}
        >
          <form
            className="download-choice"
            onSubmit={(event) => {
              event.preventDefault();
              if (selected) void send(task, selected);
            }}
          >
            {!targets.length ? (
              <p>
                {t(
                  "没有可用的下载实例。",
                  "No download instances are available.",
                )}
              </p>
            ) : targets.length < 6 ? (
              <fieldset>
                <legend>{t("下载到", "Download to")}</legend>
                {targets.map((target) => (
                  <label key={target.key}>
                    <input
                      type="radio"
                      name="instance"
                      checked={selection === target.key}
                      onChange={() => setSelection(target.key)}
                    />
                    <span>
                      {target.name}
                      <small>{target.engine}</small>
                    </span>
                  </label>
                ))}
              </fieldset>
            ) : (
              <label>
                {t("下载到", "Download to")}
                <select
                  name="instance"
                  value={selected?.key ?? ""}
                  onChange={(event) => setSelection(event.target.value)}
                >
                  <option value="">
                    {t("选择实例…", "Select an instance…")}
                  </option>
                  {targets.map((target) => (
                    <option value={target.key} key={target.key}>
                      {target.name} · {target.engine}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <footer>
              <Button
                type="button"
                className="secondary"
                onPress={() => setTask(undefined)}
              >
                {t("取消", "Cancel")}
              </Button>
              <Button type="submit" className="primary" disabled={!selected}>
                {t("提交任务", "Submit task")}
              </Button>
            </footer>
          </form>
        </IdentityDialog>
      )}
    </>
  );
  return { targets, busy, start, submitTo, controls, discovery, accountChanged };
}
