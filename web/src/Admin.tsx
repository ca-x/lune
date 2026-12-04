import {
  lazy,
  Suspense,
  useEffect,
  useId,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { TabPanel } from "react-aria-components";
import SettingsTabs from "./SettingsTabs";
import { DiscoverySettings, TVBoxSettings } from "./AdminServiceSettings";
import { useSearchParams } from "react-router-dom";
import { SourcePreferences } from "./PlaybackSources";
import { PersonalSubscriptionSettings } from "./PersonalSubscriptions";
import { cmsSourceEntries, DelegatedSourceMaintenance, OwnerSourceBulk } from "./SitePlaybackSources";
import { LiveSourceChecks, LiveSourceSetup } from "./LiveSources";
import Backup from "./Backup";
import AdminEmby, { withEmbyTokens } from "./AdminEmby";
import AdminDiscoveryChecks from "./AdminDiscoveryChecks";
import OidcDiagnostics from "./OidcDiagnostics";
import { ListSkeleton } from "./ListSkeleton";
import { Archive, Check, Clapperboard, Compass, Info, KeyRound, List, Plus, Radio, RotateCcw, Save, Settings2, ShieldCheck, Trash2, TvMinimalPlay, UsersRound } from "lucide-react";
import {
  ApiError,
  api,
  client,
  message,
  post,
  query,
  useApi,
  type Session,
  type Site,
} from "./api";
import { Button, Empty, Problem, TextInput, Waiting } from "./ui";
import { useLang, useText, type Lang } from "./preferences";
import { localizedSiteName } from "./messages";
import IdentityDialog from "./IdentityDialog";
import LoadingMascot from "./LoadingMascot";
import SiteLicense from "./SiteLicense";
import { CloudLibrarySettings } from "./CloudLibrarySettings";
import { refreshPluginCatalog, usePluginEnabled } from "./plugins";
import { notifyDownloadChange } from "./DownloadAction";
const Permissions = lazy(() => import("./Permissions"));
const SourceDiagnostics = lazy(() => import("./SourceDiagnostics"));
const LoginProviders = lazy(() => import("./LoginProviders"));
type Config = Record<string, unknown>;
type User = {
  username: string;
  loginName: string;
  nickname: string | null;
  role: string;
  banned: boolean;
  createdAt: number;
};
type Invite = {
  code: string;
  disabled?: boolean;
  status: string;
  currentUses: number;
  maxUses: number;
};
type SubscriptionSettings = {
  URL?: string;
  URLs?: string[];
  AutoUpdate?: boolean;
  LastCheck?: string;
};
function readDraft(draft: string): Config | undefined {
  try {
    const value = JSON.parse(draft);
    return value && typeof value === "object" && !Array.isArray(value)
      ? value
      : undefined;
  } catch {
    return undefined;
  }
}
function validPanSouAddress(value: unknown) {
  if (typeof value !== "string") return false;
  try {
    const url = new URL(value.trim());
    return (url.protocol === "https:" || url.protocol === "http:") &&
      !url.username && !url.password;
  } catch {
    return false;
  }
}
function Subscription({
  draft,
  edit,
}: {
  draft: string;
  edit: (value: Config) => void;
}) {
  const t = useText(),
    [busy, setBusy] = useState(false),
    [error, setError] = useState(""),
    [review, setReview] = useState(false),
    [typed, setTyped] = useState<{ text: string; key: string }>();
  const current = readDraft(draft);
  const settings = current?.ConfigSubscribtion as
    SubscriptionSettings | undefined;
  const urls = Array.isArray(settings?.URLs)
    ? settings.URLs.filter((url) => typeof url === "string")
    : typeof settings?.URL === "string" && settings.URL.trim()
      ? [settings.URL]
      : [];
  const urlKey = JSON.stringify(urls);
  const previousDraft = useRef(draft);
  previousDraft.current = draft;
  function updateSettings(patch: SubscriptionSettings) {
    if (current)
      edit({ ...current, ConfigSubscribtion: { ...settings, ...patch } });
    setReview(false);
  }
  async function fetchSources(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!urls.length || !current || busy) return;
    setBusy(true);
    setError("");
    setReview(false);
    try {
      const mediaKeys = [
        "api_site",
        "lives",
        "live_sources",
        "SourceConfig",
        "LiveConfig",
        "custom_category",
        "CustomCategories",
        "cache_time",
      ];
      const draftMedia = Object.fromEntries(
        mediaKeys.filter((k) => k in current).map((k) => [k, current[k]]),
      );
      const { mergedMedia } = await post<{ mergedMedia: Config }>(
        "/api/admin/config_subscription/fetch",
        { urls, draft_media: draftMedia },
      );
      if (previousDraft.current !== draft)
        throw Error(
          t(
            "配置已更改，请重新读取订阅。",
            "The configuration changed. Fetch the subscription again.",
          ),
        );
      const next = { ...current };
      for (const k of mediaKeys) delete next[k];
      Object.assign(next, mergedMedia);
      next.ConfigSubscribtion = {
        ...(next.ConfigSubscribtion as SubscriptionSettings),
        LastCheck: new Date().toISOString(),
      };
      edit(next);
      setReview(true);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details>
      <summary>
        {t("从订阅导入影视源", "Import sources from a subscription")}
      </summary>
      <form className="subscription-form" onSubmit={fetchSources}>
        <label>
          {t("订阅地址", "Subscription URLs")}
          <textarea
            name="urls"
            rows={3}
            required
            spellCheck={false}
            aria-describedby="subscription-format"
            value={typed?.key === urlKey ? typed.text : urls.join("\n")}
            disabled={!current || busy}
            onChange={(e) => {
              const text = e.target.value;
              const next = [
                ...new Set(
                  text
                    .split(/\r?\n/)
                    .map((line) => {
                      const value = line.trim();
                      try {
                        const url = new URL(value);
                        url.hash = "";
                        return url.href;
                      } catch {
                        return value;
                      }
                    })
                    .filter(Boolean),
                ),
              ];
              setTyped({ text, key: JSON.stringify(next) });
              updateSettings({
                URL: undefined,
                URLs: next,
                LastCheck: "",
                AutoUpdate: next.length > 0 && settings?.AutoUpdate === true,
              });
            }}
          />
        </label>
        <p id="subscription-format">
          {t(
            "每行一个 HTTP(S) 地址，支持 JSON 和 Base58。订阅越多，读取和合并可能越慢。",
            "Enter one HTTP(S) URL per line. JSON and Base58 are supported. More subscriptions can take longer to fetch and merge.",
          )}
        </p>
        <Button
          className="secondary"
          type="submit"
          disabled={!current || busy || !urls.length}
        >
          {busy
            ? t("读取中…", "Fetching…")
            : t("读取订阅", "Fetch subscription")}
        </Button>
      </form>
      <label className="check-label">
        <input
          type="checkbox"
          checked={settings?.AutoUpdate === true}
          disabled={!current || busy || !urls.length}
          onChange={(e) => updateSettings({ AutoUpdate: e.target.checked })}
        />
        {t("保存后每天自动更新", "Refresh daily after saving")}
      </label>
      {error && <Problem>{error}</Problem>}
      {review && (
        <p role="status">
          {t(
            "已合并订阅片源。检查后保存配置。",
            "Subscription sources merged. Review the changes before saving.",
          )}
        </p>
      )}
    </details>
  );
}
function SiteSettings({
  draft,
  edit,
}: {
  draft: string;
  edit: (value: Config) => void;
}) {
  const t = useText(),
    current = readDraft(draft),
    site = current?.SiteConfig as Config | undefined;
  const netdisk = current?.NetDiskConfig as Config | undefined;
  const danmu = current?.DanmuApiConfig as Config | undefined;
  const concurrencyId = useId();
  const concurrencyProfiles = [
    { id: "low", label: t("省资源", "Low resource") },
    { id: "balanced", label: t("均衡", "Balanced") },
    { id: "high", label: t("高并发", "Higher concurrency") },
  ] as const;
  const selectedProfile = concurrencyProfiles.findIndex(({ id }) => site?.VerifiedHlsConcurrency === id);
  const concurrency = selectedProfile === -1 ? 1 : selectedProfile;
  const lang = useLang(),
    [typingIn, setTypingIn] = useState<Lang | null>(null);
  const name = typeof site?.SiteName === "string" ? site.SiteName : "";
  function change(k: string, v: unknown) {
    if (current) edit({ ...current, SiteConfig: { ...site, [k]: v } });
  }
  return (
    <section className="identity-block site-preferences">
      <h2>{t("站点设置", "Site settings")}</h2>
      <div className="site-preference-groups">
        <fieldset disabled={!current}>
          <legend>{t("站点信息", "Site information")}</legend>
          <label>
            {t("站点名称", "Site name")}
            <TextInput
              value={typingIn === lang ? name : localizedSiteName(name, lang)}
              onBlur={() => setTypingIn(null)}
              onChange={(e) => {
                setTypingIn(lang);
                change("SiteName", e.target.value);
              }}
            />
          </label>
          <label>
            {t("站点公告", "Announcement")}
            <textarea
              rows={2}
              value={String(site?.Announcement ?? "")}
              onChange={(e) => change("Announcement", e.target.value)}
            />
          </label>
        </fieldset>
        <fieldset disabled={!current}>
          <legend>{t("片源搜索", "Source search")}</legend>
          <label>
            {t("每个片源最多搜索页数", "Search pages per source")}
            <TextInput
              type="number"
              min="1"
              max="50"
              value={String(site?.SearchDownstreamMaxPage ?? 5)}
              onChange={(e) => {
                const n = Number(e.target.value);
                if (Number.isInteger(n) && n >= 1 && n <= 50)
                  change("SearchDownstreamMaxPage", n);
              }}
            />
          </label>
          <label className="check-label">
            <input
              type="checkbox"
              checked={site?.FluidSearch !== false}
              onChange={(e) => change("FluidSearch", e.target.checked)}
            />
            {t(
              "逐源显示搜索结果",
              "Show search results as each source responds",
            )}
          </label>
        </fieldset>
        <fieldset disabled={!current}>
          <legend>{t("内容权限", "Content access")}</legend>
          <label className="check-label">
            <input type="checkbox" checked={site?.ShowAdultContent === true}
              onChange={(e) => change("ShowAdultContent", e.target.checked)} />
            {t("默认允许成人片源", "Allow adult sources by default")}
          </label>
          <small>{t("用户组和账号可覆盖站点默认。", "Group and account settings can override this default.")}</small>
          <label className="check-label">
            <input type="checkbox" checked={site?.DisableYellowFilter === true}
              onChange={(e) => change("DisableYellowFilter", e.target.checked)} />
            {t("向有权限的账号显示普通片源中的成人分类", "Show adult categories from general sources to permitted accounts")}
          </label>
        </fieldset>
        <fieldset disabled={!current}>
          <legend>{t("视频播放", "Video playback")}</legend>
          <label className="check-label">
            <input type="checkbox" checked={danmu?.enabled === true} onChange={(event) => {
              if (current) edit({ ...current, DanmuApiConfig: { ...danmu, enabled: event.target.checked } });
            }} />
            {t("启用弹幕", "Enable danmu")}
          </label>
          <small>{t("启用后，普通账号可在播放器查找弹幕，并自行决定是否显示。",
            "Viewers can find comments in the player and choose whether to show them.")}</small>
          <div className="site-playback-concurrency">
            <label htmlFor={concurrencyId}>{t("已验证分段的回源并发", "Verified segment fetch concurrency")}</label>
            <input id={concurrencyId} type="range" min={0} max={2} step={1} value={concurrency}
              aria-valuetext={concurrencyProfiles[concurrency].label} aria-describedby={`${concurrencyId}-help`}
              onChange={(event) => change("VerifiedHlsConcurrency", concurrencyProfiles[event.target.valueAsNumber].id)} />
            <div className="site-playback-concurrency-labels" aria-hidden="true">
              {concurrencyProfiles.map(({ id, label }, index) => (
                <span key={id} data-current={index === concurrency || undefined}>{label}</span>
              ))}
            </div>
            <small id={`${concurrencyId}-help`}>{t(
              "默认均衡。实际并发随正在播放的分片而变，大分片会受内存预算约束。",
              "Balanced by default. Actual concurrency follows playback demand and the memory budget for large segments.",
            )}</small>
          </div>
        </fieldset>
        <fieldset disabled={!current}>
          <legend>{t("网盘搜索", "Cloud drive search")}</legend>
          <label className="check-label">
            <input type="checkbox" checked={netdisk?.enabled === true} onChange={(event) => {
              if (current) edit({ ...current, NetDiskConfig: { ...netdisk, enabled: event.target.checked } });
            }} />
            {t("启用网盘搜索", "Enable cloud drive search")}
          </label>
          <label>
            {t("PanSou 服务地址", "PanSou server URL")}
            <TextInput type="url" value={typeof netdisk?.pansouUrl === "string" ? netdisk.pansouUrl : ""}
              onChange={(event) => {
                if (current) edit({ ...current, NetDiskConfig: { ...netdisk, pansouUrl: event.target.value } });
              }} />
          </label>
          <small>{t("填写已部署的 PanSou 服务根地址。", "Enter the base URL of your PanSou server.")}</small>
        </fieldset>
      </div>
    </section>
  );
}
function SourceSetup({ config, edit, mode, saved }: {
  config?: Config;
  edit: (value: Config) => void;
  mode: "add" | "manage";
  saved: boolean;
}) {
  const t = useText();
  const adding = mode === "add";
  const [selected, select] = useState("");
  const [feedback, setFeedback] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    if (saved) setFeedback("");
  }, [saved]);
  const sources: Record<string, Config> = Object.create(null);
  for (const [key, row] of cmsSourceEntries(config)) if (!Object.hasOwn(sources, key)) sources[key] = row;
  const entries = Object.entries(sources);
  const source = adding ? undefined : sources[selected];
  const value = (key: string) => typeof source?.[key] === "string" ? String(source[key]) : "";
  function apply(sources: Record<string, Config>) {
    if (!config) return;
    const updated: Config = { ...config, api_site: sources };
    delete updated.SourceConfig;
    edit(updated);
    setError("");
    setFeedback(t("已更新草稿。保存配置后生效。", "Draft updated. Save the configuration to apply it."));
  }
  return (
    <>
      {!adding && (entries.length ? (
        <label className="source-editor-select">
          {t("选择 CMS 播放源", "Select a CMS source")}
          <select value={source ? selected : ""} onChange={(e) => {
            select(e.target.value);
            setError("");
            setFeedback("");
          }}>
            <option value="">{t("请选择", "Select…")}</option>
            {entries.map(([key, row]) => (
              <option key={key} value={key}>{String(row?.name || key)}{row?.is_adult === true ? " · 18+" : ""}</option>
            ))}
          </select>
        </label>
      ) : <Empty title={t("暂无站点 CMS 播放源", "No site CMS sources configured")} />)}
      {(adding || source) && <form className="source-form cms-source-form" key={selected} onSubmit={(e) => {
        e.preventDefault();
        const form = e.currentTarget;
        const data = new FormData(form);
        const key = selected || String(data.get("key")).trim();
        const name = String(data.get("name")).trim();
        const address = String(data.get("url")).trim();
        if (!key || !name || !/^https?:\/\//i.test(address)) {
          setError(t("请输入名称、标识和 HTTP(S) 地址。", "Enter a name, key, and an HTTP(S) URL."));
          return;
        }
        if (!source && Object.hasOwn(sources, key)) {
          setError(t("标识已存在。可在列表中编辑这个源。", "That key already exists. Edit the source from the list."));
          return;
        }
        apply({ ...sources, [key]: { ...source, name, api: address, is_adult: data.has("adult"), disabled: data.has("disabled") } });
        if (adding) form.reset();
      }}>
        <label>
          {t("标识", "Source key")}
          <TextInput name="key" required maxLength={128} pattern="[^+]+" defaultValue={selected} readOnly={!!source} />
        </label>
        <label>
          {t("显示名称", "Display name")}
          <TextInput name="name" required defaultValue={value("name") || selected} />
        </label>
        <label className="cms-source-address">
          {t("苹果 CMS 接口", "Apple CMS URL")}
          <TextInput type="url" name="url" required defaultValue={value("api")} />
        </label>
        <label className="check-label">
          <input type="checkbox" name="adult" key={String(source?.is_adult === true)} defaultChecked={source?.is_adult === true} />
          {t("标记为成人内容（18+）", "Mark as adult content (18+)")}
        </label>
        <label className="check-label">
          <input type="checkbox" name="disabled" key={String(source?.disabled === true)} defaultChecked={source?.disabled === true} />
          {t("停用片源", "Disable source")}
        </label>
        <div className="inline-actions">
          <Button className="secondary" type="submit" disabled={!config}>
            <Plus size={16} aria-hidden />
            {source ? t("更新草稿", "Update draft") : t("添加到草稿", "Add to draft")}
          </Button>
          {source && <Button className="secondary" type="button" onPress={() => {
            const next = { ...sources };
            delete next[selected];
            apply(next);
            select("");
          }}>{t("从草稿移除", "Remove from draft")}</Button>}
        </div>
      </form>}
      {error && <Problem>{error}</Problem>}
      {feedback && <p role="status">{feedback}</p>}
    </>
  );
}
type AccountDialog =
  | { kind: "add" }
  | { kind: "manage"; user: User }
  | { kind: "invite"; code: string };

function Accounts() {
  const t = useText(),
    users = useApi<{ users: User[] }>("/api/admin/user"),
    invites = useApi<{ codes: Invite[] }>("/api/admin/invites");
  const me = client.getQueryData<Session>(["/api/session"]);
  const [dialog, setDialog] = useState<AccountDialog | null>(null),
    [busy, setBusy] = useState(false),
    lock = useRef(false);
  const [error, setError] = useState(""),
    [notice, setNotice] = useState("");
  function open(next: AccountDialog | null) {
    setError("");
    setNotice("");
    setDialog(next);
    setAccountAction("");
  }
  async function mutate(
    url: string,
    write: () => Promise<unknown>,
    success: string,
  ) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await write();
      setDialog(null);
      setNotice(success);
    } catch (e) {
      setError(message(e));
    } finally {
      try {
        await client.invalidateQueries({ queryKey: [url] });
      } finally {
        lock.current = false;
        setBusy(false);
      }
    }
  }
  const roleName = (u: User) =>
    u.role === "owner"
      ? t("站长", "Owner")
      : u.role === "admin"
        ? t("管理员", "Administrator")
        : t("普通用户", "Member");
  const [accountAction, setAccountAction] = useState("");
  const actions =
    dialog?.kind === "manage"
      ? [
          {
            id: "renameUser",
            label: t("修改登录用户名", "Change username"),
            detail: t("保存后，该成员可以用新的用户名登录。", "The new username takes effect immediately."),
          },
          dialog.user.banned
            ? {
                id: "unban",
                label: t("解除封禁", "Restore access"),
                detail: t(
                  "该用户可以重新登录。",
                  "This member can sign in again.",
                ),
              }
            : {
                id: "ban",
                label: t("封禁用户", "Suspend account"),
                detail: t(
                  "该用户将退出登录，解除封禁后才能重新登录。",
                  "This member will be signed out and can sign in again after access is restored.",
                ),
              },
          ...(me?.role === "owner"
            ? [
                {
                  id: "changePassword",
                  label: t("重置密码", "Reset password"),
                  detail: t(
                    "该用户将退出登录，并可用新密码登录。",
                    "This member will be signed out and can sign in with the new password.",
                  ),
                },
                dialog.user.role === "admin"
                  ? {
                      id: "cancelAdmin",
                      label: t("撤销管理权限", "Remove admin access"),
                      detail: t(
                        "该用户将退出登录，再次登录后将失去管理权限。",
                        "This member will be signed out and will lose access to administration.",
                      ),
                    }
                  : {
                      id: "setAdmin",
                      label: t("授予管理权限", "Grant admin access"),
                      detail: t(
                        "该用户将退出登录，再次登录后可以管理普通用户及邀请码。",
                        "This member will be signed out. When they sign in again, they can manage members and invitations.",
                      ),
                    },
              ]
            : []),
          {
            id: "deleteUser",
            label: t("删除用户", "Delete account"),
            detail: t(
              "删除后，账号和个人数据将被永久移除。",
              "This permanently removes the account and its personal data.",
            ),
          },
        ]
      : [];
  const selectedAction = actions.find((action) => action.id === accountAction);
  return (
    <div className="identity-accounts admin-section">
      <section className="identity-block">
        <header className="identity-row">
          <h2>{t("用户账号", "Members")}</h2>
          <Button
            className="secondary"
            disabled={busy}
            onPress={() => open({ kind: "add" })}
          >
            <Plus size={16} aria-hidden />
            {t("添加用户", "Add member")}
          </Button>
        </header>
        {users.isError ? (
          <Problem retry={() => void users.refetch()}>
            {message(users.error)}
          </Problem>
        ) : !users.data ? (
          <ListSkeleton count={4} label={t("正在读取用户账号…", "Loading members…")} />
        ) : (
          <ul className="identity-records">
            {users.data.users.map((u) => (
              <li key={u.username}>
                <div>
                  <strong><bdi>{u.loginName}</bdi></strong>
                  <small>
                    {roleName(u)}
                    {u.nickname && u.nickname !== u.loginName && <> · <bdi>{u.nickname}</bdi></>}
                    {u.banned && t(" · 已封禁", " · Suspended")}
                  </small>
                </div>
                {me?.admin &&
                  u.username !== me.username &&
                  (u.role === "user" ||
                    (u.role === "admin" && me.role === "owner")) && (
                    <Button
                      className="secondary"
                      disabled={busy}
                      aria-label={t(
                        `管理用户 ${u.loginName}`,
                        `Manage account ${u.loginName}`,
                      )}
                      onPress={() => open({ kind: "manage", user: u })}
                    >
                      {t("管理", "Manage")}
                    </Button>
                  )}
              </li>
            ))}
          </ul>
        )}
      </section>
      <section className="identity-block">
        <header className="identity-row">
          <h2>{t("邀请码", "Invitation codes")}</h2>
          <Button
            className="secondary"
            disabled={busy}
            onPress={() =>
              mutate(
                "/api/admin/invites",
                () => post("/api/admin/invites", { maxUses: 1 }),
                t("已生成一次性邀请码", "Single-use invitation created"),
              )
            }
          >
            <Plus size={16} aria-hidden />
            {t("生成一次性邀请码", "Create single-use code")}
          </Button>
        </header>
        {invites.isError ? (
          <Problem retry={() => void invites.refetch()}>
            {message(invites.error)}
          </Problem>
        ) : !invites.data ? (
          <ListSkeleton count={2} label={t("正在读取邀请码…", "Loading invitation codes…")} />
        ) : invites.data.codes.length ? (
          <ul className="identity-records">
            {invites.data.codes.map((v) => (
              <li key={v.code}>
                <div>
                  <strong>{v.code}</strong>
                  <small>
                    {v.disabled
                      ? t("已停用", "Disabled")
                      : v.status === "expired"
                        ? t("已过期", "Expired")
                        : v.status === "used_up"
                          ? t("已用尽", "Used up")
                          : t(
                              `已用 ${v.currentUses} / ${v.maxUses} 次`,
                              `${v.currentUses} of ${v.maxUses} uses`,
                            )}
                  </small>
                </div>
                <Button
                  className="icon-btn"
                  aria-label={t(
                    `删除邀请码 ${v.code}`,
                    `Delete invitation ${v.code}`,
                  )}
                  disabled={busy}
                  onPress={() => open({ kind: "invite", code: v.code })}
                >
                  <Trash2 size={17} aria-hidden />
                </Button>
              </li>
            ))}
          </ul>
        ) : (
          <p>{t("暂无邀请码。", "No invitation codes yet.")}</p>
        )}
      </section>
      {!dialog && error && <Problem>{error}</Problem>}
      {notice && <p role="status">{notice}</p>}
      {dialog && (
        <IdentityDialog
          busy={busy}
          onDismiss={() => open(null)}
          title={
            dialog.kind === "add"
              ? t("添加用户", "Add member")
              : dialog.kind === "invite"
                ? t(
                    `删除邀请码 ${dialog.code}？`,
                    `Delete invitation ${dialog.code}?`,
                  )
                : t(
                    `管理用户 ${dialog.user.loginName}`,
                    `Manage account ${dialog.user.loginName}`,
                  )
          }
        >
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const fields = Object.fromEntries(new FormData(e.currentTarget));
              if (dialog.kind === "add") {
                void mutate(
                  "/api/admin/user",
                  () =>
                    post("/api/admin/user", {
                      action: "add",
                      expectedUser: me?.username,
                      ...fields,
                    }),
                  t("已添加用户", "Member added"),
                );
              } else if (dialog.kind === "invite") {
                void mutate(
                  "/api/admin/invites",
                  () =>
                    api(query("/api/admin/invites", { code: dialog.code }), {
                      method: "DELETE",
                    }),
                  t("已删除邀请码", "Invitation deleted"),
                );
              } else if (selectedAction && me) {
                void mutate(
                  "/api/admin/user",
                  () =>
                    post("/api/admin/user", {
                      ...fields,
                      action: selectedAction.id,
                      expectedUser: me.username,
                      targetUsername: dialog.user.username,
                      expectedTarget: dialog.user,
                    }),
                  t("用户账号已更新", "Account updated"),
                );
              }
            }}
          >
            {dialog.kind === "add" ? (
              <>
                <label>
                  {t("用户名", "Username")}
                  <TextInput
                    name="targetUsername"
                    required
                    autoComplete="off"
                    pattern="[A-Za-z0-9_]{3,20}"
                    title={t(
                      "3 至 20 个字母、数字或下划线",
                      "3–20 letters, numbers or underscores",
                    )}
                  />
                </label>
                <label>
                  {t("初始密码", "Initial password")}
                  <TextInput
                    name="targetPassword"
                    type="password"
                    required
                    minLength={6}
                    autoComplete="new-password"
                  />
                </label>
              </>
            ) : dialog.kind === "invite" ? (
              <p>
                {t(
                  "删除后，该邀请码将无法用于注册。",
                  "People will no longer be able to register with this code.",
                )}
              </p>
            ) : (
              <>
                <label>
                  {t("账号操作", "Account action")}
                  <select
                    required
                    value={accountAction}
                    onChange={(e) => {
                      setAccountAction(e.target.value);
                      setError("");
                    }}
                  >
                    <option value="" disabled>
                      {t("选择操作", "Choose an action")}
                    </option>
                    {actions.map((action) => (
                      <option key={action.id} value={action.id}>
                        {action.label}
                      </option>
                    ))}
                  </select>
                </label>
                {selectedAction && <p>{selectedAction.detail}</p>}
                {accountAction === "renameUser" && (
                  <label>
                    {t("新用户名", "New username")}
                    <TextInput
                      name="newUsername"
                      required
                      autoComplete="off"
                      autoCapitalize="none"
                      spellCheck={false}
                      pattern="[A-Za-z0-9_]{3,20}"
                      minLength={3}
                      maxLength={20}
                      title={t(
                        "3 至 20 个字母、数字或下划线",
                        "3–20 letters, numbers or underscores",
                      )}
                    />
                  </label>
                )}
                {accountAction === "changePassword" && (
                  <label>
                    {t("新密码", "New password")}
                    <TextInput
                      name="targetPassword"
                      type="password"
                      required
                      minLength={6}
                      autoComplete="new-password"
                    />
                  </label>
                )}
              </>
            )}
            {error && <Problem>{error}</Problem>}
            <footer>
              <Button
                className="secondary"
                disabled={busy}
                onPress={() => open(null)}
              >
                {t("取消", "Cancel")}
              </Button>
              <Button
                type="submit"
                className={
                  dialog.kind === "invite" || accountAction === "deleteUser"
                    ? "identity-danger"
                    : "primary"
                }
                disabled={busy || (dialog.kind === "manage" && !selectedAction)}
              >
                {busy
                  ? t("保存中…", "Saving…")
                  : dialog.kind === "add"
                    ? t("创建账号", "Create account")
                    : dialog.kind === "invite"
                      ? t("删除邀请码", "Delete invitation")
                      : (selectedAction?.label ?? t("确认", "Confirm"))}
              </Button>
            </footer>
          </form>
        </IdentityDialog>
      )}
    </div>
  );
}
function SiteAbout() {
  const t = useText();
  const site = useApi<Site>("/api/server-config");
  const [replay, setReplay] = useState(0);
  return (
    <section className="site-about">
      <div className="site-about-art" aria-hidden="true">
        <LoadingMascot size="large" key={replay} />
      </div>
      <div className="site-about-copy">
        <h2>{t("月白", "LUNE")}</h2>
        {site.data?.Version ? (
          <dl><dt>{t("版本", "Version")}</dt><dd><code>{site.data.Version}</code></dd></dl>
        ) : site.isPending ? (
          <Waiting />
        ) : (
          <Problem retry={site.refetch}>
            {t("无法读取版本信息。", "Could not read the version.")}
          </Problem>
        )}
        <Button className="text-action site-about-replay" type="button" onPress={() => setReplay((previous) => previous + 1)}>
          <RotateCcw size={16} aria-hidden />
          {t("重播动画", "Replay animation")}
        </Button>
      </div>
    </section>
  );
}

function SourceManagementTabs({ label, list, add }: {
  label: string;
  list: ReactNode;
  add?: ReactNode;
}) {
  const t = useText();
  if (!add) return <div className="source-list-panel">{list}</div>;
  return (
    <SettingsTabs compact label={label} defaultSelectedKey="list" items={[
      { id: "list", label: t("列表", "List"), icon: List },
      { id: "add", label: t("添加配置", "Add sources"), icon: Plus },
    ]}>
      <TabPanel id="list" className="source-list-panel" shouldForceMount>{list}</TabPanel>
      <TabPanel id="add" shouldForceMount>{add}</TabPanel>
    </SettingsTabs>
  );
}

function SourceListDisclosure({ label, children }: { label: string; children: ReactNode }) {
  const [opened, setOpened] = useState(false);
  return (
    <details className="source-list-disclosure" onToggle={(event) => {
      if (event.currentTarget.open) setOpened(true);
    }}>
      <summary>{label}</summary>
      {opened && <div className="source-list-disclosure-content">{children}</div>}
    </details>
  );
}

export default function Admin() {
  const [params] = useSearchParams();
  const operator = client.getQueryData<Session>(["/api/session"]);
  const openlist = usePluginEnabled("openlist");
  const xiaoya = usePluginEnabled("xiaoya");
  const t = useText(),
    owner = operator?.role === "owner",
    config = useQuery({
      queryKey: ["/api/admin/config_file", "editor"],
      enabled: owner,
      queryFn: async ({ signal }) => {
        const response = await fetch("/api/admin/config_file", {
          signal,
          credentials: "same-origin",
        });
        if (!response.ok)
          throw Error(`${response.status} ${response.statusText}`);
        return {
          value: (await response.json()) as Config,
          version: response.headers.get("etag"),
        };
      },
    }),
    embyTokens = useRef(new Map<string, string>()),
    baseVersion = useRef<string | null>(null),
    [conflict, setConflict] = useState(false),
    [draft, setDraft] = useState(""),
    [changed, setChanged] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState(""),
    [saved, setSaved] = useState(false);
  useEffect(() => {
    if (config.data && !changed) {
      setDraft(JSON.stringify(config.data.value, null, 2));
      baseVersion.current = config.data.version;
    }
  }, [config.data, changed]);
  function editDraft(value: Config) {
    setDraft(JSON.stringify(value, null, 2));
    setChanged(true);
    setSaved(false);
  }
  async function save(e: FormEvent) {
    e.preventDefault();
    if (busy || !changed) return;
    setError("");
    setSaved(false);
    setBusy(true);
    try {
      let obj;
      try {
        obj = JSON.parse(draft);
      } catch {
        throw Error(t("请输入有效的 JSON。", "Enter valid JSON."));
      }
      if (!obj || Array.isArray(obj) || typeof obj !== "object")
        throw Error(
          t(
            "配置内容必须是 JSON 对象。",
            "Configuration must be a JSON object.",
          ),
        );
      for (const key of ["SiteConfig", "UserConfig"])
        if (!(key in obj) && config.data?.value[key])
          obj[key] = config.data.value[key];
      if (
        obj.NetDiskConfig?.enabled === true &&
        JSON.stringify(obj.NetDiskConfig) !== JSON.stringify(config.data?.value.NetDiskConfig) &&
        !validPanSouAddress(obj.NetDiskConfig.pansouUrl)
      )
        throw Error(t(
          "启用网盘搜索前，请填写有效的 PanSou 服务地址。",
          "Enter a valid PanSou server URL to enable cloud drive search.",
        ));
      if (!withEmbyTokens(obj, embyTokens.current))
        throw Error(t("请重新输入 Emby 令牌。", "Re-enter the Emby token."));
      const librariesChanged = ["OpenListConfig", "XiaoyaConfig"].some((key) =>
        JSON.stringify(obj[key]) !== JSON.stringify(config.data?.value[key]));
      await api("/api/admin/config_file", {
        method: "PUT",
        headers: baseVersion.current ? { "If-Match": baseVersion.current } : {},
        body: JSON.stringify(obj),
      });
      embyTokens.current.clear();
      await Promise.all([config.refetch(), refreshPluginCatalog()]);
      setConflict(false);
      setChanged(false);
      setSaved(true);
      if (librariesChanged) {
        notifyDownloadChange();
        void client.invalidateQueries({ queryKey: ["file-library"] });
      }
      await client.invalidateQueries({
        predicate: (q) =>
          (q.queryKey[0] === "integrations" && (q.queryKey[1] === "/api/tvbox/status" ||
            (typeof q.queryKey[1] === "string" && q.queryKey[1].startsWith("/api/emby/")))) ||
          (typeof q.queryKey[0] === "string" &&
          /^\/api\/(admin\/playback-sources|server-config|sources|source-browser|live|detail|discovery\/providers|netdisk|player-tools\/capabilities)/.test(
            q.queryKey[0],
          )),
      });
    } catch (e) {
      if (e instanceof ApiError && e.status === 412) {
        setConflict(true);
        setError(
          t(
            "站点配置已更新。请载入最新版本，再重新应用更改。",
            "The site configuration has changed. Load the latest version, then apply your changes again.",
          ),
        );
      } else setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  const configFeedback = (
    <>
      {error && <Problem>{error}</Problem>}
      {conflict && (
        <Button
          className="secondary"
          type="button"
          onClick={async () => {
            const next = await config.refetch();
            if (next.isError || !next.data) {
              setError(message(next.error));
              return;
            }
            setDraft(JSON.stringify(next.data.value, null, 2));
            embyTokens.current.clear();
            baseVersion.current = next.data.version;
            setChanged(false);
            setConflict(false);
            setError("");
          }}
        >
          {t(
            "舍弃草稿并载入最新版本",
            "Discard draft and load latest version",
          )}
        </Button>
      )}
      <div className="inline-actions config-save">
        <Button
          type="submit"
          className="primary"
          disabled={busy || conflict || !changed}
        >
          <Save size={16} aria-hidden />
          {busy
            ? t("保存中…", "Saving…")
            : t("保存配置", "Save configuration")}
        </Button>
        {saved && (
          <span role="status">
            <Check size={16} />
            {t("已保存", "Saved")}
          </span>
        )}
      </div>
    </>
  );
  const items = [
    ...(owner ? [{ id: "config", label: t("站点配置", "Site settings"), icon: Settings2 }] : []),
    ...(owner ? [{ id: "login", label: t("登录提供商", "Login providers"), icon: KeyRound }] : []),
    { id: "users", label: t("用户", "Accounts"), icon: UsersRound },
    { id: "access", label: t("权限", "Permissions"), icon: ShieldCheck },
    { id: "sources", label: t("播放源", "Playback sources"), icon: Clapperboard },
    { id: "live", label: t("直播源", "Live TV sources"), icon: Radio },
    ...(owner ? [
      { id: "tvbox", label: t("电视订阅", "TVBox subscription"), icon: TvMinimalPlay },
      { id: "discovery", label: t("发现服务", "Discovery services"), icon: Compass },
      { id: "backup", label: t("备份与恢复", "Backups"), icon: Archive },
    ] : []),
    { id: "about", label: t("关于", "About"), icon: Info },
  ];
  const section = items.find(({ id }) => id === params.get("section"))?.id ?? items[0].id;
  const sourceTab = owner && params.get("sourcesTab") === "add" ? "add" : "mine";
  const sourceDraft = readDraft(draft);
  function sourceEditor(children: ReactNode, listLabel?: string) {
    if (config.isError) return <Problem retry={config.refetch}>{message(config.error)}</Problem>;
    if (config.isPending || !draft) {
      return listLabel ? <ListSkeleton count={3} label={listLabel} /> : <Waiting />;
    }
    return (
      <section className="admin-section identity-config">
        {children}
        <form onSubmit={save}>{configFeedback}</form>
      </section>
    );
  }
  return (
    <div className="identity-admin">
      <header className="page-intro">
        <h1>{t("站点管理", "Administration")}</h1>
      </header>
      <SettingsTabs
        key={params.get("section")}
        label={t("管理类别", "Administration sections")}
        defaultSelectedKey={section}
        items={items}
      >
        <TabPanel id="sources">
          <SettingsTabs key={sourceTab} compact label={t("播放源分区", "Playback source sections")} defaultSelectedKey={sourceTab} items={[
            { id: "mine", label: t("我的播放源", "My playback sources"), icon: List },
            ...(operator?.admin ? [{ id: "site", label: t("站点播放源", "Site playback sources"), icon: Clapperboard }] : []),
            ...(owner ? [{ id: "add", label: t("添加配置", "Add sources"), icon: Plus }] : []),
          ]}>
            <TabPanel id="mine" shouldForceMount><SourcePreferences /></TabPanel>
            {operator?.admin && <TabPanel id="site" className="source-list-panel" shouldForceMount>
              {owner ? sourceEditor(<>
                {sourceDraft && <OwnerSourceBulk config={sourceDraft} edit={editDraft} busy={busy || conflict} changed={changed} />}
                <fieldset className="site-source-editor" disabled={busy || conflict}>
                  <legend className="sr-only">{t("单个播放源维护", "Individual source maintenance")}</legend>
                  <SourceListDisclosure label={t("编辑单个播放源", "Edit an individual source")}>
                    <div className="identity-block config-tools">
                      <SourceSetup config={sourceDraft} edit={editDraft} mode="manage" saved={saved} />
                      <AdminEmby config={sourceDraft} edit={editDraft} secrets={embyTokens.current} mode="manage" saved={saved} />
                      {openlist && <CloudLibrarySettings kind="openlist" config={sourceDraft} edit={editDraft} mode="manage" saved={saved} />}
                      {xiaoya && <CloudLibrarySettings kind="xiaoya" config={sourceDraft} edit={editDraft} mode="manage" saved={saved} />}
                    </div>
                  </SourceListDisclosure>
                </fieldset>
              </>, t("正在读取站点播放源…", "Loading site playback sources…")) : <DelegatedSourceMaintenance key={operator.username} user={operator.username} />}
              <div className="source-list-tools">
                <SourceListDisclosure label={t("为用户分配播放源", "Assign sources to a user")}>
                  <Suspense fallback={<ListSkeleton count={2} label={t("正在读取用户权限…", "Loading member permissions…")} />}>
                    <Permissions sourcesOnly />
                  </Suspense>
                </SourceListDisclosure>
                <SourceListDisclosure label={t("检查播放源", "Check playback sources")}>
                  <Suspense fallback={<ListSkeleton variant="cards" count={2} label={t("正在读取播放源诊断…", "Loading playback source diagnostics…")} />}>
                    <SourceDiagnostics />
                  </Suspense>
                </SourceListDisclosure>
              </div>
            </TabPanel>}
            {owner && <TabPanel id="add" shouldForceMount>{sourceEditor(
              <section className="identity-block config-tools">
                <h2>{t("站点播放源配置", "Site playback source setup")}</h2>
                <SourceSetup config={sourceDraft} edit={editDraft} mode="add" saved={saved} />
                <AdminEmby config={sourceDraft} edit={editDraft} secrets={embyTokens.current} mode="add" saved={saved} />
                {openlist && <CloudLibrarySettings kind="openlist" config={sourceDraft} edit={editDraft} mode="add" saved={saved} />}
                {xiaoya && <CloudLibrarySettings kind="xiaoya" config={sourceDraft} edit={editDraft} mode="add" saved={saved} />}
                <Subscription draft={draft} edit={editDraft} />
              </section>,
            )}</TabPanel>}
          </SettingsTabs>
        </TabPanel>
        <TabPanel id="live">
          <SourceManagementTabs
            label={t("直播源分区", "Live TV source sections")}
            list={<>
              <div className="source-list-tools">
                {owner && (
                  <SourceListDisclosure label={t("管理站点直播源", "Manage site live TV sources")}>
                    {sourceEditor(
                      <LiveSourceSetup mode="manage" config={sourceDraft} edit={editDraft} saved={saved} />,
                      t("正在读取站点直播源…", "Loading site live TV sources…"),
                    )}
                  </SourceListDisclosure>
                )}
                <SourceListDisclosure label={t("检查直播源", "Check live TV sources")}>
                  <LiveSourceChecks />
                </SourceListDisclosure>
              </div>
              <SourcePreferences kind="iptv" />
            </>}
            add={owner && sourceEditor(
              <LiveSourceSetup mode="add" config={sourceDraft} edit={editDraft} saved={saved} />,
            )}
          />
        </TabPanel>
        <TabPanel id="users">
          <Accounts />
        </TabPanel>
        <TabPanel id="access">
          <Suspense fallback={<ListSkeleton count={3} label={t("正在读取用户权限…", "Loading member permissions…")} />}>
            <Permissions />
          </Suspense>
        </TabPanel>
        {owner && <TabPanel id="login">
          <Suspense fallback={<ListSkeleton count={3} label={t("正在读取登录提供商…", "Loading login providers…")} />}>
            <LoginProviders />
            {config.data && <OidcDiagnostics draft={JSON.stringify(config.data.value)} />}
          </Suspense>
        </TabPanel>}
        {owner && (
          <TabPanel id="backup">
            <Backup />
          </TabPanel>
        )}
        {owner && (
          <TabPanel id="config">
            {config.isPending ? (
              <Waiting />
            ) : config.isError ? (
              <Problem retry={() => config.refetch()}>
                {message(config.error)}
              </Problem>
            ) : (
              <section className="admin-section identity-config">
                <SiteSettings draft={draft} edit={editDraft} />
                <form onSubmit={save}>{configFeedback}</form>
                <PersonalSubscriptionSettings />
              </section>
            )}
          </TabPanel>
        )}
        {owner && <TabPanel id="tvbox">
          {config.isPending ? <Waiting /> : config.isError ? (
            <Problem retry={config.refetch}>{message(config.error)}</Problem>
          ) : (
            <section className="admin-section identity-config">
              <TVBoxSettings config={readDraft(draft)} edit={editDraft} />
              <form onSubmit={save}>{configFeedback}</form>
            </section>
          )}
        </TabPanel>}
        {owner && <TabPanel id="discovery">
          {config.isPending ? <Waiting /> : config.isError ? (
            <Problem retry={config.refetch}>{message(config.error)}</Problem>
          ) : (
            <section className="admin-section identity-config">
              <DiscoverySettings config={readDraft(draft)} edit={editDraft} />
              <section className="identity-block config-tools"><AdminDiscoveryChecks draft={draft} /></section>
              <form onSubmit={save}>{configFeedback}</form>
            </section>
          )}
        </TabPanel>}
        <TabPanel id="about">
          <SiteAbout />
          {operator && <SiteLicense key={operator.username} session={operator} />}
        </TabPanel>
      </SettingsTabs>
    </div>
  );
}
