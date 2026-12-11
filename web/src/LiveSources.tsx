import { useEffect, useId, useState } from "react";
import { api, message, query } from "./api";
import { usePluginSources } from "./plugins";
import { useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Empty, Problem, TextInput } from "./ui";

type Config = Record<string, unknown>;
type Entry = Config & {
  name?: string;
  url?: string;
  epg?: string;
  ua?: string;
};

function playlistUrl(value: string) {
  const url = new URL(value.trim());
  if (url.protocol !== "http:" && url.protocol !== "https:")
    throw new TypeError();
  url.hash = "";
  return url;
}

function savedUrl(value?: string) {
  try {
    return value ? playlistUrl(value).href : undefined;
  } catch {
    return undefined;
  }
}

export function LiveSourceSetup({
  mode,
  config,
  edit,
  saved,
}: {
  mode: "add" | "manage";
  config?: Config;
  edit: (value: Config) => void;
  saved: boolean;
}) {
  const t = useText();
  const [urls, setUrls] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const nameHint = useId();
  const lines = urls.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const batch = lines.length > 1;
  useEffect(() => {
    if (saved) setStatus("");
  }, [saved]);
  const sources: Record<string, Entry> = Array.isArray(config?.LiveConfig)
    ? Object.fromEntries(
        config.LiveConfig.filter((row) => typeof row?.key === "string").map(
          (row) => [row.key, row],
        ),
      )
    : ((config?.live_sources ?? config?.lives ?? {}) as Record<string, Entry>);

  function write(next: Record<string, Entry>) {
    if (!config) return;
    const updated: Config = { ...config, lives: next };
    delete updated.LiveConfig;
    delete updated.live_sources;
    edit(updated);
  }
  function add() {
    setError("");
    setStatus("");
    try {
      const chosenName = batch ? "" : name.trim();
      const next = { ...sources };
      const seen = new Set(Object.values(next).map((row) => savedUrl(row.url)));
      let added = 0;
      for (const line of lines) {
        const url = playlistUrl(line);
        if (seen.has(url.href)) continue;
        seen.add(url.href);
        const key = `live-${Array.from(
          crypto.getRandomValues(new Uint8Array(12)),
          (byte) => byte.toString(16).padStart(2, "0"),
        ).join("")}`;
        const label = url.pathname.split("/").filter(Boolean).at(-1);
        next[key] = {
          name: chosenName || (label ? `${url.hostname} · ${label}` : url.hostname),
          ...(chosenName ? { custom_name: true } : {}),
          url: url.href,
        };
        added++;
      }
      if (added) write(next);
      setUrls("");
      setName("");
      setStatus(
        t(
          `已添加 ${added} 个直播源，跳过 ${lines.length - added} 个重复地址。保存配置后生效。`,
          `Added ${added} and skipped ${lines.length - added} duplicate URLs. Save configuration to apply.`,
        ),
      );
    } catch {
      setError(
        t(
          "请输入有效的 HTTP(S) 订阅地址，每行一个。",
          "Enter valid HTTP(S) playlist URLs, one per line.",
        ),
      );
    }
  }
  function update(key: string, row: Entry) {
    setError("");
    setStatus("");
    if (row.url != null) {
      const address = savedUrl(row.url);
      if (!address) {
        setError(
          t(
            "请输入有效的 HTTP(S) 订阅地址。",
            "Enter a valid HTTP(S) playlist URL.",
          ),
        );
        return;
      }
      if (
        Object.entries(sources).some(
          ([id, entry]) => id !== key && savedUrl(entry.url) === address,
        )
      ) {
        setError(t("此订阅地址已存在。", "This playlist URL already exists."));
        return;
      }
      row.url = address;
    }
    write({ ...sources, [key]: { ...sources[key], ...row } });
    setStatus(
      t(
        "已更新草稿，保存配置后生效。",
        "Draft updated. Save configuration to apply.",
      ),
    );
  }
  return (
    <section className="identity-block config-tools">
      {mode === "add" && <h2>{t("添加站点直播源", "Add site live TV sources")}</h2>}
      {!config ? (
        <Problem>
          {t(
            "暂时无法读取站点配置。",
            "Site configuration is unavailable.",
          )}
        </Problem>
      ) : (
        <>
          {mode === "add" && <form
            className="source-form live-source-add"
            onSubmit={(event) => {
              event.preventDefault();
              add();
            }}
          >
            <label>
              {t(
                "直播订阅地址（M3U 或 TXT，每行一个）",
                "Live playlist URLs (M3U or TXT, one per line)",
              )}
              <textarea
                rows={3}
                value={urls}
                onChange={(event) => setUrls(event.target.value)}
                required
              />
            </label>
            <label>
              {t("显示名称（可选）", "Display name (optional)")}
              <TextInput value={name} onChange={(event) => setName(event.target.value)}
                disabled={batch} aria-describedby={batch ? nameHint : undefined} />
            </label>
            {batch && <p id={nameHint}>{t(
              "批量添加使用默认名称。可在列表中逐个改名。",
              "Bulk additions use default names. Rename individual sources in the list.",
            )}</p>}
            <Button type="submit" className="secondary" disabled={!urls.trim()}>
              {t("添加到草稿", "Add to draft")}
            </Button>
          </form>}
          {mode === "manage" && (Object.keys(sources).length ? <ul className="live-source-config-list">
            {Object.entries(sources).map(([key, row]) => (
              <li key={key}>
                <details>
                  <summary>
                    {row.name || key}
                    {row.disabled === true && t(" · 已停用", " · Disabled")}
                  </summary>
                  <form
                    key={JSON.stringify(row)}
                    className="source-form"
                    onSubmit={(event) => {
                      event.preventDefault();
                      const data = new FormData(event.currentTarget);
                      const name = String(data.get("name") ?? "").trim();
                      if (!name) return;
                      update(key, {
                        name,
                        ...(name !== (row.name || key) ? { custom_name: true } : {}),
                        url: String(data.get("url")),
                        epg: String(data.get("epg")).trim(),
                        ua: String(data.get("ua")).trim(),
                        disabled: data.has("disabled"),
                        is_adult: data.has("adult"),
                      });
                    }}
                  >
                    <label>
                      {t("显示名称", "Display name")}
                      <TextInput
                        name="name"
                        defaultValue={row.name || key}
                        required
                      />
                    </label>
                    <label>
                      {t("直播订阅地址", "Live playlist URL")}
                      <TextInput
                        name="url"
                        type="url"
                        defaultValue={row.url}
                        required
                      />
                    </label>
                    <label>
                      {t(
                        "节目单地址（可选）",
                        "Programme guide URL (optional)",
                      )}
                      <TextInput name="epg" type="url" defaultValue={row.epg} />
                    </label>
                    <label>
                      {t("User-Agent（可选）", "User-Agent (optional)")}
                      <TextInput name="ua" defaultValue={row.ua} />
                    </label>
                    <label className="check-label">
                      <input
                        name="disabled"
                        type="checkbox"
                        defaultChecked={row.disabled === true}
                      />
                      {t("在站点停用", "Disable for the site")}
                    </label>
                    <label className="check-label">
                      <input
                        name="adult"
                        type="checkbox"
                        defaultChecked={row.is_adult === true}
                      />
                      {t("成人内容", "Adult content")}
                    </label>
                    <div className="inline-actions">
                      <Button type="submit" className="secondary">
                        {t("更新草稿", "Update draft")}
                      </Button>
                      <Button
                        className="secondary"
                        onPress={() => {
                          const next = { ...sources };
                          delete next[key];
                          write(next);
                          setError("");
                          setStatus(
                            t(
                              "已从草稿移除，保存配置后生效。",
                              "Removed from the draft. Save configuration to apply.",
                            ),
                          );
                        }}
                      >
                        {t("从草稿移除", "Remove from draft")}
                      </Button>
                    </div>
                  </form>
                </details>
              </li>
            ))}
          </ul> : <Empty figure="live" title={t("暂无站点直播源", "No site live TV sources configured")} />)}
          {error && <Problem>{error}</Problem>}
          {status && <p role="status">{status}</p>}
        </>
      )}
    </section>
  );
}

export function LiveSourceChecks() {
  const t = useText();
  const sources = usePluginSources("iptv");
  const [key, setKey] = useState("");
  const [result, setResult] = useState<{
    source: string;
    count?: number;
    error?: string;
  }>();
  const [busy, setBusy] = useState(false);
  const current =
    sources.data?.find((source) => source.key === key) ?? sources.data?.[0];
  async function check() {
    if (!current || busy) return;
    const source = current.key;
    setResult(undefined);
    setBusy(true);
    try {
      const listing = await api<{ data: unknown[] }>(
        query("/api/live/channels", { source }),
      );
      setResult({ source, count: listing.data.length });
    } catch (error) {
      setResult({ source, error: message(error) });
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="admin-section identity-config">
      <section className="identity-block">
        <h2>{t("直播源检查", "Live TV source checks")}</h2>
        {sources.isPending ? (
          <ListSkeleton count={1} label={t("正在读取直播源…", "Loading live TV sources…")} />
        ) : sources.isError ? (
          <Problem retry={sources.refetch}>{message(sources.error)}</Problem>
        ) : !current ? (
          <Empty figure="live"
            title={t("暂无已启用的直播源", "No enabled live TV sources")}
          />
        ) : (
          <form
            className="source-form"
            onSubmit={(event) => {
              event.preventDefault();
              void check();
            }}
          >
            <label>
              {t("直播源", "Live TV source")}
              <select
                value={current.key}
                disabled={busy}
                onChange={(event) => {
                  setKey(event.target.value);
                  setResult(undefined);
                }}
              >
                {sources.data?.map((source) => (
                  <option key={source.key} value={source.key}>
                    {source.name}
                  </option>
                ))}
              </select>
            </label>
            <Button type="submit" className="secondary" disabled={busy}>
              {busy
                ? t("正在读取…", "Reading…")
                : t("读取频道列表", "Read channel list")}
            </Button>
            {result?.source === current.key &&
              (result.error || !result.count ? (
                <Problem>
                  {result.error ||
                    t(
                      "订阅没有可播放的频道。",
                      "The playlist contains no playable channels.",
                    )}
                </Problem>
              ) : (
                <p role="status">
                  {t(
                    `已读取 ${result.count} 个频道。`,
                    `Read ${result.count} channels.`,
                  )}
                </p>
              ))}
          </form>
        )}
      </section>
    </section>
  );
}
