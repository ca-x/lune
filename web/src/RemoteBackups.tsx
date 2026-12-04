import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  CalendarClock,
  CheckCircle2,
  CloudUpload,
  FolderOpen,
  HardDrive,
  Plus,
} from "lucide-react";
import { api, ApiError, client, query } from "./api";
import IdentityDialog from "./IdentityDialog";
import { usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Problem } from "./ui";
import "./remote-backups.css";

const base = "/api/admin/remote-backups";
const defaultIntervalMinutes = 1440;
type Connection = {
  kind: "webdav" | "s3";
  endpoint: string;
  path: string;
  username?: string;
  bucket?: string;
  region?: string;
  accessKeyId?: string;
};
type Backend = Connection & {
  id: string;
  revision: string;
  name: string;
  enabled: boolean;
  intervalMinutes: number;
  dailyAtUtc?: string;
  hasPassword: boolean;
  hasSecretAccessKey: boolean;
  hasBackupPassword: boolean;
  lastRunAt: number | null;
  lastStatus: "idle" | "running" | "success" | "failed";
  nextRunAt: number | null;
};
type RemoteFile = {
  name: string;
  modified: string;
  size: number;
  etag: string;
};
type T = ReturnType<typeof useText>;
type Feedback = { text: string; error?: boolean };
type TestResult = {
  ok: boolean;
  reason: "ok" | "authentication" | "directory" | "timeout" | "network" | "protocol";
};

function testFeedback(result: TestResult, t: T): Feedback {
  if (result.ok && result.reason === "ok")
    return {
      text: t("连接成功，可以读取远端目录。", "Connected. The remote directory is readable."),
    };
  const reasons = {
    authentication: t(
      "远端认证失败，请检查账号和访问凭据。",
      "Authentication failed. Check the account and access credentials.",
    ),
    directory: t(
      "无法读取目录，请检查目录、存储桶及读取权限。",
      "Directory unavailable. Check the folder, bucket and read permissions.",
    ),
    timeout: t("远端连接超时，请稍后重试。", "The connection timed out. Try again."),
    network: t(
      "无法连接远端，请检查地址和网络。",
      "Cannot reach the remote server. Check the address and network.",
    ),
    protocol: t(
      "远端响应格式异常，请检查协议与服务地址。",
      "Unexpected response. Check the protocol and server URL.",
    ),
  };
  return {
    error: true,
    text: reasons[result.reason as keyof typeof reasons] ?? reasons.protocol,
  };
}
function requiresReload(error: unknown): error is ApiError {
  return error instanceof ApiError && (error.status === 404 || error.status === 409);
}
function errorText(err: unknown, t: T, restoring = false) {
  const code = err instanceof ApiError ? err.status : 0;
  switch (code) {
    case 400:
      return restoring
        ? t(
            "无法恢复，请检查备份文件和解密密码。",
            "Restore failed. Check the backup file and its decryption password.",
          )
        : t(
            "配置无效，请检查地址、目录和凭据。",
            "Invalid configuration. Check the address, directory and credentials.",
          );
    case 401:
      return t("请重新登录。", "Please sign in again.");
    case 403:
      return t(
        "远端备份未启用或当前账号无权操作。",
        "Remote backups are disabled or your account lacks access.",
      );
    case 404:
      return t(
        "目标或备份文件已不存在，请刷新。",
        "The destination or backup file is missing. Refresh the list.",
      );
    case 409:
      return t(
        "目标正在使用或配置已变更，请刷新后重试。",
        "The destination is busy or has changed. Refresh and try again.",
      );
    case 429:
      return t("备份服务繁忙，请稍后重试。", "The backup service is busy. Try again shortly.");
    case 502:
      return t(
        "远端操作失败，请检查连接和访问权限。",
        "The remote operation failed. Check the connection and permissions.",
      );
    case 504:
      return t(
        "远端操作超时，请刷新并核对执行结果。",
        "The remote operation timed out. Refresh to check its status.",
      );
    default:
      return t(
        "请求未完成，请检查网络并重试。",
        "Request did not complete. Check the network and try again.",
      );
  }
}
function FeedbackLine({ value }: { value: Feedback | null }) {
  if (!value) return null;
  return value.error ? (
    <Problem>{value.text}</Problem>
  ) : (
    <p className="remote-feedback" role="status">
      <CheckCircle2 size={17} aria-hidden />
      {value.text}
    </p>
  );
}
function useOperation() {
  const t = useText(),
    active = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(""),
    [feedback, setFeedback] = useState<Feedback | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  async function run<R>(
    key: string,
    request: (signal: AbortSignal) => Promise<R>,
    done: (data: R) => void,
    failed?: (error: unknown) => void,
  ) {
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy(key);
    setFeedback(null);
    try {
      const result = await request(controller.signal);
      if (!controller.signal.aborted) done(result);
    } catch (error) {
      if (!controller.signal.aborted) {
        setFeedback({
          error: true,
          text: errorText(error, t, key === "restore"),
        });
        failed?.(error);
      }
    } finally {
      if (!controller.signal.aborted) {
        active.current = null;
        setBusy("");
      }
    }
  }
  return { busy, feedback, setFeedback, run };
}
function send<R>(path: string, method: string, body: unknown, signal: AbortSignal) {
  return api<R>(path, {
    method,
    body: JSON.stringify(body),
    signal,
    cache: "no-store",
  });
}
function connectionFields(c: Connection): Connection {
  const { kind, endpoint, path } = c;
  return kind === "webdav"
    ? { kind, endpoint, path, username: c.username || "" }
    : {
        kind,
        endpoint,
        path,
        bucket: c.bucket,
        region: c.region,
        accessKeyId: c.accessKeyId,
      };
}
function credentialScope(c: Connection) {
  const connection = connectionFields(c);
  try {
    const url = new URL(connection.endpoint);
    if (!url.pathname.endsWith("/")) url.pathname += "/";
    connection.endpoint = url.href;
  } catch {
    // Keep an incomplete address distinct while it is being edited.
  }
  connection.path = connection.path.replace(/^\/+|\/+$/g, "");
  return JSON.stringify(connection);
}
function bytes(size: number, lang: string) {
  const unit = size >= 1048576 ? "MiB" : size >= 1024 ? "KiB" : "B";
  const divisor = { B: 1, KiB: 1024, MiB: 1048576 }[unit];
  return `${new Intl.NumberFormat(lang, { maximumFractionDigits: 1 }).format(size / divisor)} ${unit}`;
}
function date(value: number | string | null, lang: string, t: T) {
  const time = value === null || value === "" ? NaN : new Date(value).getTime();
  return Number.isFinite(time)
    ? `${new Intl.DateTimeFormat(lang, { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" }).format(time)} UTC`
    : t("时间未知", "Time unavailable");
}

function TargetEditor({
  target,
  close,
  saved,
  onConflict,
}: {
  target?: Backend;
  close: () => void;
  saved: (target: Backend) => void;
  onConflict?: (error: ApiError) => void;
}) {
  const t = useText(),
    op = useOperation(),
    form = useRef<HTMLFormElement>(null);
  const [draft, setDraft] = useState<Connection>(
    target ? connectionFields(target) : { kind: "webdav", endpoint: "", path: "", username: "" },
  );
  const savedInterval = target?.intervalMinutes ?? defaultIntervalMinutes;
  const [enabled, setEnabled] = useState(target?.enabled ?? false);
  const [daily, setDaily] = useState(!!target?.dailyAtUtc);
  const [intervalMinutes, setIntervalMinutes] = useState(String(savedInterval));
  const [dailyAtUtc, setDailyAtUtc] = useState(target?.dailyAtUtc ?? "02:00");
  const dav = draft.kind === "webdav",
    pending = !!op.busy;
  const scope = credentialScope(draft);
  const same = target && credentialScope(target) === scope;
  const hasAccessSecret = dav ? target?.hasPassword : target?.hasSecretAccessKey;
  const keep = same && hasAccessSecret;
  const retained = t("已保存，留空保留", "Saved · leave blank to keep");
  function update(field: keyof Connection, value: string) {
    setDraft({ ...draft, [field]: value });
  }
  function submit(testing: boolean) {
    const node = form.current;
    if (!node) return;
    if (testing) {
      for (const field of node.querySelectorAll<HTMLInputElement>("[data-connection] input")) {
        if (!field.reportValidity()) return;
      }
    }
    const data = new FormData(node),
      str = (k: string) => String(data.get(k) ?? "");
    try {
      const address = new URL(draft.endpoint);
      if (
        !/^https?:$/.test(address.protocol) ||
        !address.hostname ||
        address.username ||
        address.password ||
        address.search ||
        address.hash
      )
        throw Error();
    } catch {
      op.setFeedback({
        error: true,
        text: t(
          "请输入 HTTP(S) 服务地址，凭据请填写在单独的输入框。",
          "Enter an HTTP(S) service URL and put credentials in their own fields.",
        ),
      });
      return;
    }
    const connection = {
      ...connectionFields(draft),
      ...(dav && draft.username && str("password") ? { password: str("password") } : {}),
      ...(!dav && str("secretAccessKey") ? { secretAccessKey: str("secretAccessKey") } : {}),
      ...(target ? { revision: target.revision } : {}),
    };
    function conflict(error: unknown) {
      if (requiresReload(error)) onConflict?.(error);
    }
    if (testing) {
      void op.run(
        "test",
        (signal) =>
          send<TestResult>(
            `${base}/test`,
            "POST",
            { ...connection, ...(target ? { id: target.id } : {}) },
            signal,
          ),
        (r) => op.setFeedback(testFeedback(r, t)),
        conflict,
      );
    } else {
      const body = {
        ...connection,
        name: str("name").trim(),
        enabled,
        intervalMinutes: daily ? savedInterval : Number(intervalMinutes),
        ...(daily ? { dailyAtUtc } : {}),
        ...(str("backupPassword") ? { backupPassword: str("backupPassword") } : {}),
      };
      void op.run(
        "save",
        (signal) =>
          send<Backend>(
            target ? `${base}/${encodeURIComponent(target.id)}` : base,
            target ? "PUT" : "POST",
            body,
            signal,
          ),
        saved,
        conflict,
      );
    }
  }
  return (
    <IdentityDialog
      title={target ? t("编辑备份目标", "Edit destination") : t("添加备份目标", "Add destination")}
      onDismiss={close}
      busy={pending}
    >
      <form
        className="remote-editor"
        ref={form}
        onChange={() => op.setFeedback(null)}
        onSubmit={(e) => {
          e.preventDefault();
          submit(false);
        }}
      >
        <fieldset disabled={pending} className="remote-fields">
          <label>
            {t("目标名称", "Destination name")}
            <input name="name" required maxLength={100} defaultValue={target?.name} />
          </label>
          <label>
            {t("存储类型", "Storage type")}
            <select
              value={draft.kind}
              onChange={(e) =>
                setDraft(
                  e.target.value === "s3"
                    ? {
                        kind: "s3",
                        endpoint: "",
                        path: "",
                        bucket: "",
                        region: "us-east-1",
                        accessKeyId: "",
                      }
                    : { kind: "webdav", endpoint: "", path: "", username: "" },
                )
              }
            >
              <option value="webdav">WebDAV</option>
              <option value="s3">S3</option>
            </select>
          </label>
        </fieldset>
        <fieldset disabled={pending} className="remote-fields" data-connection>
          <legend>{t("连接", "Connection")}</legend>
          <label className="remote-wide">
            {dav ? t("WebDAV 目录地址", "WebDAV directory URL") : t("S3 服务地址", "S3 endpoint URL")}
            <input
              type="url"
              value={draft.endpoint}
              required
              onChange={(e) => update("endpoint", e.target.value.trim())}
              autoCapitalize="none"
              spellCheck={false}
            />
          </label>
          {!dav && (
            <>
              <label>
                {t("存储桶", "Bucket")}
                <input
                  required
                  value={draft.bucket ?? ""}
                  onChange={(e) => update("bucket", e.target.value.trim())}
                />
              </label>
              <label>
                {t("区域", "Region")}
                <input
                  required
                  value={draft.region ?? ""}
                  onChange={(e) => update("region", e.target.value.trim())}
                />
              </label>
            </>
          )}
          <label className="remote-wide">
            {dav
              ? t("子目录（可选）", "Subfolder (optional)")
              : t("对象前缀（可选）", "Object prefix (optional)")}
            <input value={draft.path} onChange={(e) => update("path", e.target.value)} />
          </label>
          <label>
            {dav
              ? t("用户名（留空匿名）", "Username (blank for anonymous)")
              : t("访问密钥 ID", "Access key ID")}
            <input
              required={!dav}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              value={(dav ? draft.username : draft.accessKeyId) ?? ""}
              onChange={(e) => update(dav ? "username" : "accessKeyId", e.target.value.trim())}
            />
          </label>
          <label>
            {dav ? t("登录密码", "Login password") : t("私有访问密钥", "Secret access key")}
            <input
              key={scope}
              disabled={dav && !draft.username}
              type="password"
              name={dav ? "password" : "secretAccessKey"}
              required={!keep && (!dav || !!draft.username)}
              placeholder={keep ? retained : undefined}
              autoComplete="new-password"
            />
          </label>
          {dav && target?.hasPassword && !draft.username && (
            <small className="remote-wide">
              {t(
                "保存后将清除原登录密码，并使用匿名访问。",
                "Saving clears the stored login password and uses anonymous access.",
              )}
            </small>
          )}
          <div className="remote-wide remote-test">
            <Button className="secondary" disabled={pending} onPress={() => submit(true)}>
              {op.busy === "test"
                ? t("正在测试连接…", "Testing connection…")
                : t("测试连接", "Test connection")}
            </Button>
          </div>
        </fieldset>
        {op.feedback && <FeedbackLine value={op.feedback} />}
        <fieldset disabled={pending} className="remote-fields">
          <legend>{t("备份与计划", "Backup and schedule")}</legend>
          <label className="remote-wide">
            {t("备份加密密码", "Backup encryption password")}
            <input
              name="backupPassword"
              type="password"
              required={!target?.hasBackupPassword}
              placeholder={target?.hasBackupPassword ? retained : undefined}
              autoComplete="new-password"
            />
          </label>
          <label className="identity-check remote-wide">
            <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
            {t("启用自动备份", "Enable automatic backups")}
          </label>
          <fieldset className="remote-schedule-mode">
            <legend>{t("执行方式", "Schedule type")}</legend>
            <div className="remote-schedule-options">
              <label className="identity-check">
                <input
                  type="radio"
                  name="scheduleMode"
                  value="interval"
                  checked={!daily}
                  onChange={() => setDaily(false)}
                />
                {t("按间隔", "Interval")}
              </label>
              <label className="identity-check">
                <input
                  type="radio"
                  name="scheduleMode"
                  value="daily"
                  checked={daily}
                  onChange={() => setDaily(true)}
                />
                {t("每天定时", "Daily")}
              </label>
            </div>
          </fieldset>
          {daily ? (
            <label>
              {t("每日执行时间（UTC）", "Daily time (UTC)")}
              <input
                name="dailyAtUtc"
                type="time"
                required
                step="60"
                value={dailyAtUtc}
                onChange={(e) => setDailyAtUtc(e.target.value)}
              />
            </label>
          ) : (
            <label>
              {t("间隔（分钟）", "Interval (minutes)")}
              <input
                name="intervalMinutes"
                type="number"
                required
                min="1"
                max="525600"
                step="1"
                value={intervalMinutes}
                onChange={(e) => setIntervalMinutes(e.target.value)}
              />
            </label>
          )}
        </fieldset>
        <footer>
          <Button className="secondary" onPress={close} disabled={pending}>
            {t("取消", "Cancel")}
          </Button>
          <Button className="primary" type="submit" disabled={pending}>
            {op.busy === "save" ? t("正在保存…", "Saving…") : t("保存目标", "Save destination")}
          </Button>
        </footer>
      </form>
    </IdentityDialog>
  );
}

function ObjectPicker({
  files,
  target,
  close,
  conflict,
}: {
  files: RemoteFile[];
  target: Backend;
  close: () => void;
  conflict: (error: ApiError) => void;
}) {
  const lang = useLang(),
    t = useText(),
    op = useOperation();
  const [sort, setSort] = useState("time"),
    [filter, setFilter] = useState(""),
    [selected, setSelected] = useState<RemoteFile | null>(null);
  const visible = files
    .filter((file) => file.name.toLocaleLowerCase().includes(filter.trim().toLocaleLowerCase()))
    .sort((a, b) => {
      const time = (v: string) => Date.parse(v) || 0;
      return (
        (sort === "time" ? time(b.modified) - time(a.modified) : 0) || a.name.localeCompare(b.name, lang)
      );
    });
  function restore(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!selected) return;
    const data = new FormData(event.currentTarget);
    if (data.get("confirm") !== "on") return;
    const { name, size, etag } = selected,
      backupPassword = data.get("backupPassword");
    void op.run(
      "restore",
      (signal) =>
        send(
          `${base}/restore`,
          "POST",
          {
            backendId: target.id,
            revision: target.revision,
            object: { name, size, etag },
            ...(backupPassword ? { backupPassword } : {}),
          },
          signal,
        ),
      () => {
        client.clear();
        window.location.replace("/login");
      },
      (error) => {
        if (requiresReload(error)) conflict(error);
      },
    );
  }
  return (
    <IdentityDialog
      key={selected ? "restore" : "files"}
      title={
        selected
          ? t("从远端恢复", "Restore from remote backup")
          : t("远端备份文件", "Remote backup files")
      }
      onDismiss={close}
      busy={!!op.busy}
    >
      {selected ? (
        <form onSubmit={restore}>
          <div className="remote-file-summary">
            <Archive aria-hidden size={22} />
            <div>
              <small>{target.name}</small>
              <strong>{selected.name}</strong>
              <small>
                {date(selected.modified, lang, t)} · {bytes(selected.size, lang)}
              </small>
            </div>
          </div>
          <label>
            {t("其他解密密码（可选）", "Different decryption password (optional)")}
            <input
              name="backupPassword"
              type="password"
              placeholder={t("默认使用此目标保存的密码", "Use the password saved for this destination")}
              autoComplete="off"
              disabled={!!op.busy}
            />
          </label>
          <label className="identity-check">
            <input type="checkbox" name="confirm" required disabled={!!op.busy} />
            {t(
              "我确认用此文件替换当前站点数据，并让所有账号退出登录。",
              "Replace the current site data with this file and sign everyone out.",
            )}
          </label>
          <FeedbackLine value={op.feedback} />
          <footer>
            <Button
              className="secondary"
              disabled={!!op.busy}
              onPress={() => {
                setSelected(null);
                op.setFeedback(null);
              }}
            >
              {t("返回文件列表", "Back to files")}
            </Button>
            <Button className="identity-danger" type="submit" disabled={!!op.busy}>
              {op.busy ? t("正在恢复…", "Restoring…") : t("替换并恢复", "Replace and restore")}
            </Button>
          </footer>
        </form>
      ) : (
        <div className="remote-picker">
          <p>
            {target.name} ·{" "}
            {t(`${files.length} 个文件`, `${files.length} ${files.length === 1 ? "file" : "files"}`)}
          </p>
          {files.length > 0 && (
            <>
              <label>
                {t("按文件名筛选", "Filter by filename")}
                <input type="search" value={filter} onChange={(e) => setFilter(e.target.value)} />
              </label>
              <label>
                {t("排序", "Sort by")}
                <select value={sort} onChange={(e) => setSort(e.target.value)}>
                  <option value="time">{t("最近修改优先", "Most recently modified")}</option>
                  <option value="name">{t("文件名", "Filename")}</option>
                </select>
              </label>
            </>
          )}
          {visible.length ? (
            <ul className="remote-files">
              {visible.map((file) => (
                <li key={file.name}>
                  <Button className="remote-file" onPress={() => setSelected(file)}>
                    <Archive size={18} aria-hidden />
                    <span>
                      <strong>{file.name}</strong>
                      <small>
                        {date(file.modified, lang, t)} · {bytes(file.size, lang)}
                      </small>
                    </span>
                  </Button>
                </li>
              ))}
            </ul>
          ) : (
            <p>
              {files.length
                ? t("没有匹配的文件。", "No matching files.")
                : t("此目录尚无备份文件。", "This directory has no backup files yet.")}
            </p>
          )}
        </div>
      )}
    </IdentityDialog>
  );
}

type Changes = {
  saved: (target: Backend) => void;
  removed: (id: string) => void;
  refresh: () => void;
  conflict: (error: ApiError) => void;
};
function Target({ target, changes }: { target: Backend; changes: Changes }) {
  const t = useText(),
    lang = useLang(),
    op = useOperation(),
    path = `${base}/${encodeURIComponent(target.id)}`;
  const [dialog, setDialog] = useState<"edit" | "remove" | null>(null),
    [files, setFiles] = useState<RemoteFile[] | null>(null);
  const pending = !!op.busy,
    running = target.lastStatus === "running";
  const status = {
    idle: t("尚无记录", "No runs yet"),
    running: t("进行中", "Running"),
    success: t("成功", "Succeeded"),
    failed: t("失败", "Failed"),
  }[target.lastStatus];
  function conflict(error: ApiError) {
    setDialog(null);
    setFiles(null);
    changes.conflict(error);
  }
  function checkConflict(error: unknown) {
    if (requiresReload(error)) conflict(error);
  }
  function test() {
    void op.run(
      "test",
      (signal) =>
        send<TestResult>(
          `${base}/test`,
          "POST",
          {
            ...connectionFields(target),
            id: target.id,
            revision: target.revision,
          },
          signal,
        ),
      (r) => op.setFeedback(testFeedback(r, t)),
      checkConflict,
    );
  }
  function run() {
    void op.run(
      "run",
      (signal) =>
        send<{ name: string; size: number }>(
          `${path}/run`,
          "POST",
          { revision: target.revision },
          signal,
        ),
      (file) => {
        op.setFeedback({
          text: t(
            `加密备份已上传（${bytes(file.size, lang)}）。`,
            `Encrypted backup uploaded (${bytes(file.size, lang)}).`,
          ),
        });
        changes.refresh();
      },
      (error) => {
        if (requiresReload(error)) conflict(error);
        else if (!(error instanceof ApiError) || error.status >= 500) changes.refresh();
      },
    );
  }
  function browse() {
    setFiles(null);
    void op.run(
      "browse",
      (signal) =>
        api<{ objects: RemoteFile[]; revision: string }>(
          query(`${path}/objects`, { revision: target.revision }),
          { signal, cache: "no-store" },
        ),
      (data) => {
        if (data.revision === target.revision) setFiles(data.objects);
        else conflict(new ApiError("", 409));
      },
      checkConflict,
    );
  }
  function remove() {
    void op.run(
      "remove",
      (signal) =>
        api(query(path, { revision: target.revision }), {
          method: "DELETE",
          signal,
          cache: "no-store",
        }),
      () => changes.removed(target.id),
      checkConflict,
    );
  }
  const every = new Intl.NumberFormat(lang).format(target.intervalMinutes);
  const schedule = target.dailyAtUtc
    ? t(`每天 ${target.dailyAtUtc} UTC`, `Daily at ${target.dailyAtUtc} UTC`)
    : t(`每 ${every} 分钟`, `Every ${every} minutes`);
  return (
    <article className="remote-target" aria-label={target.name}>
      <header>
        <HardDrive size={20} aria-hidden />
        <h3>{target.name}</h3>
        <span>{target.kind === "s3" ? "S3" : "WebDAV"}</span>
      </header>
      <dl>
        <div>
          <dt>
            <CalendarClock size={15} aria-hidden />
            {t("自动计划", "Schedule")}
          </dt>
          <dd>
            {target.enabled ? schedule : t("已暂停", "Paused")}
            {target.enabled && target.nextRunAt !== null && (
              <small>
                {t("下次", "Next")} · {date(target.nextRunAt, lang, t)}
              </small>
            )}
          </dd>
        </div>
        <div>
          <dt>
            <Archive size={15} aria-hidden />
            {t("最近一次执行", "Last run")}
          </dt>
          <dd className={target.lastStatus === "failed" ? "remote-failed" : undefined}>
            {status}
            {target.lastRunAt !== null && <small>{date(target.lastRunAt, lang, t)}</small>}
          </dd>
        </div>
      </dl>
      <div className="remote-actions">
        <Button className="secondary" disabled={pending || running} onPress={run}>
          <CloudUpload size={16} aria-hidden />
          {op.busy === "run" ? t("正在备份…", "Backing up…") : t("立即备份", "Back up now")}
        </Button>
        <Button className="secondary" disabled={pending} onPress={browse}>
          <FolderOpen size={16} aria-hidden />
          {op.busy === "browse" ? t("正在读取…", "Reading…") : t("浏览备份", "Browse backups")}
        </Button>
        <Button className="text-action" disabled={pending} onPress={test}>
          {op.busy === "test"
            ? t("正在测试连接…", "Testing connection…")
            : t("测试连接", "Test connection")}
        </Button>
        <Button
          className="text-action"
          disabled={pending}
          onPress={() => {
            op.setFeedback(null);
            setDialog("edit");
          }}
        >
          {t("编辑", "Edit")}
        </Button>
        <Button
          className="text-action remote-failed"
          disabled={pending || running}
          onPress={() => {
            op.setFeedback(null);
            setDialog("remove");
          }}
        >
          {t("移除", "Remove")}
        </Button>
      </div>
      {!dialog && <FeedbackLine value={op.feedback} />}
      {dialog === "edit" && (
        <TargetEditor
          target={target}
          close={() => setDialog(null)}
          saved={(result) => {
            setDialog(null);
            changes.saved(result);
          }}
          onConflict={changes.conflict}
        />
      )}
      {dialog === "remove" && (
        <IdentityDialog
          title={t("移除备份目标", "Remove destination")}
          busy={pending}
          onDismiss={() => setDialog(null)}
        >
          <p>
            {t(
              `移除「${target.name}」的配置和计划？远端已有备份将保留。`,
              `Remove the configuration and schedule for “${target.name}”? Remote backups will be kept.`,
            )}
          </p>
          <FeedbackLine value={op.feedback} />
          <footer>
            <Button className="secondary" disabled={pending} onPress={() => setDialog(null)}>
              {t("取消", "Cancel")}
            </Button>
            <Button className="identity-danger" disabled={pending} onPress={remove}>
              {t("移除目标", "Remove destination")}
            </Button>
          </footer>
        </IdentityDialog>
      )}
      {files && (
        <ObjectPicker files={files} target={target} close={() => setFiles(null)} conflict={conflict} />
      )}
    </article>
  );
}

export default function RemoteBackups() {
  const { user } = usePlugins();
  return <Destinations key={user} user={user} />;
}
function Destinations({ user }: { user: string }) {
  const t = useText(),
    key = [base, user];
  const targets = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => api<{ backends: Backend[] }>(base, { signal, cache: "no-store" }),
    gcTime: 0,
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: true,
    refetchInterval: (q) => {
      const backends = q.state.data?.backends;
      if (backends?.some((b) => b.lastStatus === "running")) return 5000;
      return backends?.some((b) => b.enabled) ? 60_000 : false;
    },
  });
  const [adding, setAdding] = useState(false),
    [feedback, setFeedback] = useState<Feedback | null>(null);
  const changes: Changes = {
    saved(target) {
      client.setQueryData<{ backends: Backend[] }>(key, (data) => ({
        backends: [...(data?.backends ?? []).filter((b) => b.id !== target.id), target],
      }));
      setAdding(false);
      setFeedback({
        text: t(`已保存「${target.name}」。`, `Saved “${target.name}”.`),
      });
      void targets.refetch();
    },
    removed(id) {
      client.setQueryData<{ backends: Backend[] }>(
        key,
        (data) => data && { backends: data.backends.filter((b) => b.id !== id) },
      );
      setFeedback({
        text: t("已移除目标，远端文件已保留。", "Destination removed. Remote files were kept."),
      });
      void targets.refetch();
    },
    conflict(error) {
      setFeedback({ error: true, text: errorText(error, t) });
      void targets.refetch();
    },
    refresh() {
      void targets.refetch();
    },
  };
  return (
    <section className="identity-block remote-backups" aria-labelledby="remote-backups-title">
      <h2 id="remote-backups-title">{t("远端备份", "Remote backups")}</h2>
      <div className="remote-destinations">
        {targets.isPending ? (
          <ListSkeleton variant="cards" count={2} label={t("正在读取远端备份目标…", "Loading remote backup destinations…")} />
        ) : targets.isError ? (
          <Problem retry={changes.refresh}>{errorText(targets.error, t)}</Problem>
        ) : (
          <>
            <div className="remote-toolbar">
              {targets.data.backends.length === 0 ? (
                <p>
                  {t(
                    "添加 WebDAV 或 S3 目标，即可保存加密副本并设置自动备份。",
                    "Add a WebDAV or S3 destination for encrypted backups and scheduling.",
                  )}
                </p>
              ) : (
                <span>
                  {t("存储目标", "Destinations")} · {targets.data.backends.length}
                </span>
              )}
              <Button
                className="secondary"
                onPress={() => {
                  setFeedback(null);
                  setAdding(true);
                }}
              >
                <Plus size={16} aria-hidden />
                {t("添加目标", "Add destination")}
              </Button>
            </div>
            <FeedbackLine value={feedback} />
            {targets.data.backends.map((b) => (
              <Target key={JSON.stringify([b.id, b.revision])} target={b} changes={changes} />
            ))}
            {adding && (
              <TargetEditor
                close={() => setAdding(false)}
                saved={changes.saved}
              />
            )}
          </>
        )}
      </div>
    </section>
  );
}
