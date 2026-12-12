import { PluginSourceIcon } from "./PluginSourceIcon";
import { useMutation, useQuery } from "@tanstack/react-query";
import { ChevronLeft, Plus, RefreshCw, Trash2 } from "lucide-react";
import { useRef, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import PluginPage from "./PluginPage";
import { api, client, message, query } from "./api";
import IdentityDialog from "./IdentityDialog";
import {
  refreshPluginCatalog,
  useEnabledSourceKeys,
  usePluginEnabled,
  usePlugins,
} from "./plugins";
import { useText } from "./preferences";
import { Empty, Problem, Waiting } from "./ui";
import "./content-source.css";

const endpoint = "/api/plugins/content-source";
type Provider = {
  id: string;
  name: string;
  sourceKey: string;
  mature?: boolean;
};
type Subscription = {
  id: string;
  url: string;
  autoUpdate: boolean;
  hiddenAdultSources?: boolean;
  lastSuccessAt: number | null;
  providers: Provider[];
};
type Config = {
  presets: { name: string; url: string; mature: boolean }[];
  subscriptions: Subscription[];
  providers: Provider[];
};
type Change =
  | { kind: "add"; url: string }
  | { kind: "schedule"; subscription: Subscription; autoUpdate: boolean }
  | { kind: "refresh" | "remove"; subscription: Subscription };

function displayAddress(address: string) {
  try {
    // Paths and query strings can carry subscription credentials.
    return new URL(address).hostname;
  } catch {
    return "";
  }
}

async function changeSubscription(user: string, action: Change) {
  if (action.kind === "remove")
    return api<Config>(query(endpoint, { expectedUser: user, id: action.subscription.id }), { method: "DELETE" });
  if (action.kind === "schedule")
    return api<Config>(query(endpoint, { expectedUser: user }), {
      method: "PATCH",
      body: JSON.stringify({ id: action.subscription.id, autoUpdate: action.autoUpdate }),
    });
  const url = action.kind === "add" ? action.url : action.subscription.url;
  return api<Config>(query(endpoint, { expectedUser: user }), { method: "PUT", body: JSON.stringify({ url }) });
}

function Manage({ user, config }: { user: string; config: Config }) {
  const t = useText();
  const enabled = useEnabledSourceKeys("playback");
  const [adding, setAdding] = useState(false),
    [removing, setRemoving] = useState<Subscription>();
  const [feedback, setFeedback] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const update = useMutation({
    mutationFn: (action: Change) => changeSubscription(user, action),
    onMutate: () => setFeedback(""),
    onSuccess: async (next, action) => {
      await client.cancelQueries({ queryKey: [endpoint, user] });
      client.setQueryData([endpoint, user], next);
      if (field.current) field.current.value = "";
      setAdding(false);
      setRemoving(undefined);
      setFeedback(
        action.kind === "schedule"
          ? t("自动更新设置已保存。", "Update preference saved.")
          : action.kind === "remove"
            ? t("订阅已移除。", "Subscription removed.")
            : action.kind === "refresh"
              ? t("片源列表已刷新。", "Source list refreshed.")
              : t("订阅已保存。", "Subscription saved."),
      );
      if (action.kind !== "schedule") await refreshPluginCatalog();
      if (action.kind === "add" || action.kind === "remove")
        heading.current?.focus();
    },
  });
  const showForm = adding || !config.subscriptions.length;
  return (
    <>
      <div className="content-source-intro">
        <h1 ref={heading} tabIndex={-1}>
          {t("小果视频源", "Xiaoguo Video Sources")}
        </h1>
        <p>
          {t(
            "添加订阅后，可在「我的播放源」管理片源，也可以在片库浏览、搜索和选集播放。18+ 片源遵循当前账号的成人内容设置。",
            "Add a subscription to manage its sources in My playback sources and use them in the library, search and episode player. 18+ sources follow this account’s adult content settings.",
          )}
        </p>
      </div>
      <section
        className="content-subscription-card"
        aria-labelledby="my-subscriptions"
      >
        <header>
          <h2 id="my-subscriptions">{t("我的订阅", "My subscriptions")}</h2>
          {!showForm && (
            <button
              className="secondary"
              type="button"
              disabled={update.isPending}
              onClick={() => {
                update.reset();
                setAdding(true);
                requestAnimationFrame(() => field.current?.focus());
              }}
            >
              <Plus size={16} aria-hidden />
              {t("添加订阅", "Add subscription")}
            </button>
          )}
        </header>
        {!!config.presets?.length && (
          <ul className="content-presets">
            {config.presets.map((preset) => {
              const saved = config.subscriptions.some(
                (entry) => entry.url === preset.url,
              );
              return (
                <li key={preset.url}>
                  <span>
                    {preset.name}
                    {preset.mature && " · 18+"}
                  </span>
                  <button
                    type="button"
                    className="secondary"
                    disabled={saved || update.isPending}
                    onClick={() =>
                      update.mutate({ kind: "add", url: preset.url })
                    }
                  >
                    {saved
                      ? t("已添加", "Added")
                      : t("添加影视源", "Add video source")}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        {showForm && (
          <form
            className="content-source-form"
            method="post"
            aria-label={t("添加订阅", "Add subscription")}
            onSubmit={(event) => {
              event.preventDefault();
              update.mutate({
                kind: "add",
                url: String(
                  new FormData(event.currentTarget).get("url") ?? "",
                ).trim(),
              });
            }}
          >
            <label>
              {t("订阅地址", "Subscription URL")}
              <input
                ref={field}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                type="url"
                name="url"
                required
                pattern="https://.+"
                title={t("请输入 HTTPS 地址", "Enter an HTTPS URL")}
                placeholder="https://"
                maxLength={4096}
                readOnly={update.isPending}
              />
            </label>
            <button
              type="submit"
              className="primary"
              disabled={update.isPending}
            >
              {update.isPending && update.variables.kind === "add"
                ? t("正在导入…", "Importing…")
                : t("导入订阅", "Import subscription")}
            </button>
            {!!config.subscriptions.length && (
              <button
                type="button"
                className="secondary"
                disabled={update.isPending}
                onClick={() => {
                  setAdding(false);
                  update.reset();
                  heading.current?.focus();
                }}
              >
                {t("取消", "Cancel")}
              </button>
            )}
          </form>
        )}
        {config.subscriptions.map((entry, i) => {
          const name =
            config.presets?.find((preset) => preset.url === entry.url)?.name ||
            `${i + 1} · ${displayAddress(entry.url)}`;
          const refreshing =
            update.isPending &&
            update.variables.kind === "refresh" &&
            update.variables.subscription.id === entry.id;
          return (
            <article className="content-subscription-entry" key={entry.id}>
              <header>
                <div>
                  <h3>{name}</h3>
                  <small>
                    {t(
                      `${entry.providers.length} 个可用片源`,
                      `${entry.providers.length} available sources`,
                    )}
                  </small>
                </div>
                <div className="content-source-actions">
                  <button
                    className="secondary"
                    type="button"
                    disabled={update.isPending}
                    aria-label={t(
                      `刷新订阅 ${name}`,
                      `Refresh subscription ${name}`,
                    )}
                    onClick={() =>
                      update.mutate({ kind: "refresh", subscription: entry })
                    }
                  >
                    <RefreshCw size={16} aria-hidden />
                    {refreshing
                      ? t("正在刷新…", "Refreshing…")
                      : t("刷新", "Refresh")}
                  </button>
                  <button
                    className="icon-btn"
                    type="button"
                    disabled={update.isPending}
                    aria-label={t(
                      `移除订阅 ${name}`,
                      `Remove subscription ${name}`,
                    )}
                    onClick={() => {
                      update.reset();
                      setRemoving(entry);
                    }}
                  >
                    <Trash2 size={17} aria-hidden />
                  </button>
                </div>
              </header>
              <label className="content-auto">
                <input
                  type="checkbox"
                  role="switch"
                  checked={entry.autoUpdate}
                  disabled={update.isPending}
                  onChange={(event) =>
                    update.mutate({
                      kind: "schedule",
                      subscription: entry,
                      autoUpdate: event.currentTarget.checked,
                    })
                  }
                />
                <span>{t("自动更新", "Automatic updates")}</span>
              </label>
              {entry.lastSuccessAt && (
                <p className="content-refresh-time">
                  {t("上次刷新成功", "Last successful refresh")}{" "}
                  <time
                    dateTime={new Date(
                      entry.lastSuccessAt * 1000,
                    ).toISOString()}
                  >
                    {new Date(entry.lastSuccessAt * 1000).toLocaleString(
                      t("zh-CN", "en-US"),
                    )}
                  </time>
                </p>
              )}
              {entry.hiddenAdultSources && (
                <p className="content-refresh-time">
                  {t(
                    "当前账号已隐藏此订阅中的 18+ 片源。",
                    "This account hides 18+ sources in this subscription.",
                  )}
                </p>
              )}
              {[false, true].map((mature) => {
                const group = entry.providers.filter(
                  (p) => Boolean(p.mature) === mature,
                );
                if (!group.length) return null;
                return (
                  <section key={String(mature)}>
                    <h4>
                      {mature
                        ? t("18+ 片源", "18+ sources")
                        : t("普通片源", "General sources")}
                    </h4>
                    <ul>
                      {group.map((item) => (
                        <li key={item.id}>
                          {enabled?.has(item.sourceKey) ? (
                            <Link
                              className="text-action"
                              to={query("/source-browser", {
                                source: item.sourceKey,
                              })}
                            >
                              {item.name}
                              <PluginSourceIcon />
                            </Link>
                          ) : (
                            <span>
                              {item.name}
                              <PluginSourceIcon />
                            </span>
                          )}
                        </li>
                      ))}
                    </ul>
                  </section>
                );
              })}
            </article>
          );
        })}
        <span className="content-source-feedback" role="status">
          {feedback}
        </span>
        {update.isError && !removing && (
          <Problem>{message(update.error)}</Problem>
        )}
      </section>
      {removing && (
        <IdentityDialog
          title={t("移除这个订阅？", "Remove this subscription?")}
          busy={update.isPending}
          onDismiss={() => setRemoving(undefined)}
        >
          <p>
            {t(
              `将移除来自 ${displayAddress(removing.url)} 的这条订阅。`,
              `This will remove the selected subscription from ${displayAddress(removing.url)}.`,
            )}
          </p>
          {update.isError && <Problem>{message(update.error)}</Problem>}
          <footer>
            <button
              type="button"
              className="secondary"
              disabled={update.isPending}
              onClick={() => setRemoving(undefined)}
            >
              {t("取消", "Cancel")}
            </button>
            <button
              type="button"
              className="primary"
              disabled={update.isPending}
              onClick={() =>
                update.mutate({ kind: "remove", subscription: removing })
              }
            >
              {t("移除订阅", "Remove subscription")}
            </button>
          </footer>
        </IdentityDialog>
      )}
    </>
  );
}

export default function ContentSource() {
  const t = useText();
  const navigate = useNavigate();
  const keys = useEnabledSourceKeys("playback");
  const { user, list } = usePlugins();
  const plugin = list.data?.plugins.find(item => item.id === "content-source");
  const enabled = usePluginEnabled("content-source");
  const config = useQuery({
    queryKey: [endpoint, user],
    enabled: enabled === true,
    queryFn: ({ signal }) =>
      api<Config>(query(endpoint, { expectedUser: user }), {
        signal,
        cache: "no-store",
      }),
    refetchOnWindowFocus: "always",
    retry: false,
  });
  if (list.isError)
    return <Problem retry={list.refetch}>{message(list.error)}</Problem>;
  if (enabled === false)
    return (
      <Empty
        title={t("内容订阅未启用", "Content subscriptions are unavailable")}
        action={
          <Link to="/plugins" className="text-action">
            {t("管理插件", "Manage plugins")}
          </Link>
        }
      />
    );
  if (config.isError)
    return <Problem retry={config.refetch}>{message(config.error)}</Problem>;
  if (!enabled || !config.data) return <Waiting />;
  if (plugin?.page) {
    const { subscriptions, presets = [] } = config.data;
    const state = {
      presets: presets.map(({ name, mature, url }) => ({ name, mature, saved: subscriptions.some(entry => entry.url === url) })),
      subscriptions: subscriptions.map(({ id, url, autoUpdate, lastSuccessAt, hiddenAdultSources, providers }, index) => ({
        id, autoUpdate, lastSuccessAt, hiddenAdultSources, host: displayAddress(url),
        name: presets.find(preset => preset.url === url)?.name || `${index + 1} · ${displayAddress(url)}`,
        providers: providers.map(({ name, mature, sourceKey }) => ({ name, mature, sourceKey: keys?.has(sourceKey) ? sourceKey : undefined })),
      })),
    };
    return <PluginPage plugin={plugin} user={user} title={t("小果视频源", "Xiaoguo Video Sources")} state={state}
      onCall={async (method, params) => {
        if (method === "plugins.open") return navigate("/plugins");
        if (method === "source.open" && typeof params === "string" && keys?.has(params) &&
          subscriptions.some(entry => entry.providers.some(provider => provider.sourceKey === params)))
          return navigate(query("/source-browser", { source: params }));
        let action: Change | undefined;
        if (method === "subscription.add" && typeof params === "string" && params.length <= 4096 && params.startsWith("https://"))
          action = { kind: "add", url: params };
        if (method === "subscription.preset" && typeof params === "number" && presets[params])
          action = { kind: "add", url: presets[params].url };
        if (params && typeof params === "object" && "id" in params) {
          const subscription = subscriptions.find(entry => entry.id === params.id);
          if (subscription && method === "subscription.refresh") action = { kind: "refresh", subscription };
          if (subscription && method === "subscription.remove") action = { kind: "remove", subscription };
          if (subscription && method === "subscription.schedule" && "autoUpdate" in params && typeof params.autoUpdate === "boolean")
            action = { kind: "schedule", subscription, autoUpdate: params.autoUpdate };
        }
        if (!action) throw new Error("Unsupported subscription action");
        const next = await changeSubscription(user, action);
        await client.cancelQueries({ queryKey: [endpoint, user] });
        client.setQueryData([endpoint, user], next);
        if (action.kind !== "schedule") await refreshPluginCatalog();
      }} />;
  }
  return (
    <section className="content-source-page">
      <Link className="back" to="/plugins">
        <ChevronLeft size={17} aria-hidden />
        {t("返回插件", "Back to plugins")}
      </Link>
      <Manage key={user} user={user} config={config.data} />
    </section>
  );
}
