import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "./api";
import { useText } from "./preferences";
import { Button, TextInput } from "./ui";

type Row = Record<string, unknown>;
type Pending = Map<string, string>;
const rowKey = (row: Row) => JSON.stringify([row.id, row.url, row.user_id]);
const pending = (v: unknown) =>
  typeof v === "object" && v !== null && "pending" in v && v.pending === true;
function rows(config: Row): Row[] {
  const emby = config.emby as { sources?: Row[] } | undefined;
  return Array.isArray(emby?.sources) ? emby.sources : [];
}
export function withEmbyTokens(config: Row, secrets: Pending) {
  for (const row of rows(config)) {
    if (row && pending(row.api_key)) {
      const key = secrets.get(rowKey(row));
      if (!key) return false;
      row.api_key = key;
    }
  }
  return true;
}

export default function AdminEmby({
  config,
  edit,
  secrets,
  mode,
  saved,
}: {
  config?: Row;
  edit: (v: Row) => void;
  secrets: Pending;
  mode: "add" | "manage";
  saved: boolean;
}) {
  const t = useText();
  const sources = config ? rows(config) : [];
  const [selected, select] = useState(0);
  const [applied, setApplied] = useState(false);
  useEffect(() => {
    if (saved) setApplied(false);
  }, [saved]);
  const adding = mode === "add";
  if (!adding && !sources.length) return null;
  const index = adding ? sources.length : Math.min(selected, sources.length - 1);
  const original = JSON.stringify(sources[index] || {});
  return (
    <details>
      <summary>{adding ? t("添加 Emby 服务器", "Add an Emby server") : t("编辑 Emby 服务器", "Edit Emby servers")}</summary>
      {!adding && <label>
        {t("选择服务器", "Select server")}
        <select
          value={index}
          onChange={(e) => {
            setApplied(false);
            select(Number(e.target.value));
          }}
        >
          {sources.map((s, i) => (
            <option key={i} value={i}>
              {String(s?.name || s?.id || t("未命名", "Untitled"))}{s?.is_adult === true ? " · 18+" : ""}
            </option>
          ))}
        </select>
      </label>}
      {config && (
        <EmbyForm
          key={index + original}
          saved={sources[index] || {}}
          secrets={secrets}
          changed={() => setApplied(false)}
          apply={(row) => {
            if (sources.some((r, i) => i !== index && r?.id === row.id))
              throw Error(
                t("服务器标识已被使用。", "That server ID is already in use."),
              );
            const list = sources.slice();
            list[index] = row;
            setApplied(true);
            edit({
              ...config,
              emby: { ...(config.emby as Row), sources: list },
            });
          }}
        />
      )}
      {applied && (
        <p role="status">
          {t(
            "已加入草稿，请保存站点配置。",
            "Added to the draft. Save the site configuration to apply it.",
          )}
        </p>
      )}
    </details>
  );
}

function EmbyForm({
  saved,
  secrets,
  apply,
  changed,
}: {
  saved: Row;
  secrets: Pending;
  apply: (row: Row) => void;
  changed: () => void;
}) {
  const t = useText();
  const [form, setForm] = useState<Row>(saved);
  const [token, setToken] = useState(() => secrets.get(rowKey(saved)) || "");
  const [status, setStatus] = useState("");
  const [testing, setTesting] = useState(false);
  const request = useRef<AbortController | null>(null);
  const savedKey =
    rowKey(form) === rowKey(saved) && !pending(saved.api_key)
      ? saved.api_key
      : undefined;
  useEffect(() => () => request.current?.abort(), []);
  function reset() {
    request.current?.abort();
    setTesting(false);
    setStatus("");
  }
  function change(field: string, value: string | boolean) {
    reset();
    changed();
    if ((field === "id" || field === "url" || field === "user_id") && token && token === secrets.get(rowKey(saved)))
      setToken("");
    setForm((prev) => ({ ...prev, [field]: value }));
  }
  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const submitter = (event.nativeEvent as SubmitEvent)
      .submitter as HTMLButtonElement | null;
    const row = { ...form, api_key: token || savedKey };
    if (submitter?.value === "apply") {
      try {
        apply({ ...row, api_key: token ? { pending: true } : savedKey });
        if (token) secrets.set(rowKey(row), token);
      } catch (error) {
        setStatus(error instanceof Error ? error.message : "");
      }
      return;
    }
    reset();
    const ctrl = new AbortController();
    request.current = ctrl;
    setTesting(true);
    try {
      const result = await api<{ authenticated: boolean }>(
        "/api/emby/admin/test",
        {
          method: "POST",
          signal: ctrl.signal,
          body: JSON.stringify(row),
        },
      );
      if (!ctrl.signal.aborted)
        setStatus(
          result.authenticated
            ? t(
                "认证成功，可以读取此用户的媒体库。",
                "Authenticated. This user’s library is accessible.",
              )
            : t(
                "可以读取此媒体库，未能确认令牌是否有效。",
                "Library readable. Token validity could not be confirmed.",
              ),
        );
    } catch (error) {
      if (!ctrl.signal.aborted)
        setStatus(
          error instanceof ApiError && error.message.includes("rejected")
            ? t(
                "Emby 拒绝了凭据，请检查令牌和用户 ID。",
                "Emby rejected the credentials. Check the token and user ID.",
              )
            : error instanceof ApiError && error.status === 400
              ? t(
                  "请核对地址和标识。更换服务器或用户时需重新输入令牌。",
                  "Check the address and IDs. Enter a new token when changing servers or users.",
                )
              : t(
                  "无法读取媒体库，请检查 Emby 地址、网络和凭据。",
                  "Could not read the library. Check the Emby address, network and credentials.",
                ),
        );
    } finally {
      if (!ctrl.signal.aborted) setTesting(false);
    }
  }
  return (
    <form
      className="inline-form"
      aria-label={t("Emby 连接", "Emby connection")}
      onSubmit={submit}
    >
      {(
        [
          ["name", t("显示名称", "Display name")],
          ["id", t("服务器标识", "Server ID")],
          ["url", t("Emby 地址", "Emby URL")],
          ["user_id", t("Emby 用户 ID", "Emby user ID")],
        ] as const
      ).map(([key, label]) => (
        <label key={key}>
          {label}
          <TextInput
            name={key}
            type={key === "url" ? "url" : "text"}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            required={key !== "name"}
            pattern={
              key === "id" || key === "user_id"
                ? "[A-Za-z0-9_\\-]{1,160}"
                : undefined
            }
            value={String(form[key] || "")}
            onChange={(e) => change(key, e.target.value)}
          />
        </label>
      ))}
      <label>
        {t("API 令牌", "API token")}
        <TextInput
          type="password"
          name="emby-token"
          autoComplete="new-password"
          required={!savedKey}
          value={token}
          placeholder={
            savedKey
              ? t("已保存，留空可继续使用", "Saved · leave blank to keep")
              : undefined
          }
          onChange={(e) => {
            reset();
            changed();
            setToken(e.target.value);
          }}
        />
      </label>
      <label className="check-label">
        <input
          type="checkbox"
          checked={form.is_adult === true}
          onChange={(event) => change("is_adult", event.target.checked)}
        />
        {t("标记为成人内容（18+）", "Mark as adult content (18+)")}
      </label>
      <Button type="submit" disabled={testing}>
        {testing
          ? t("正在验证…", "Testing…")
          : t("测试连接", "Test connection")}
      </Button>
      <button type="submit" value="apply" className="secondary">
        {t("应用到配置草稿", "Apply to configuration draft")}
      </button>
      <p role="status" aria-live="polite">
        {testing ? t("正在读取媒体库…", "Reading the library…") : status}
      </p>
    </form>
  );
}
