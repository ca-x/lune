import { useId, useState, type ReactNode } from "react";
import { BookOpen, Film, Sparkles, SquarePlay } from "lucide-react";
import { TabPanel } from "react-aria-components";
import AdminDiscoveryChecks from "./AdminDiscoveryChecks";
import PluginPage from "./PluginPage";
import { useApi } from "./api";
import { useText } from "./preferences";
import SettingsTabs from "./SettingsTabs";
import { isLocalOnlyHost } from "./tvboxAddress";
import { Button, Problem, TextInput } from "./ui";

type Config = Record<string, unknown>;
type Props = { config?: Config; edit: (value: Config) => void };
type Account = { username: string; banned: boolean };

function field(value: unknown) {
  return typeof value === "string" ? value : "";
}

export function TVBoxSettings({ config, edit }: Props) {
  const t = useText();
  const [showToken, setShowToken] = useState(false);
  const addressHelp = useId();
  const accounts = useApi<{ users: Account[] }>("/api/admin/user");
  const settings = config?.tvbox as Config | undefined;
  const localOnly = isLocalOnlyHost(location.hostname);
  const username = field(settings?.username);
  const active = accounts.data?.users.filter((account) => !account.banned) ?? [];
  function change(patch: Config) {
    if (config) edit({ ...config, tvbox: { ...settings, ...patch } });
  }
  function generateToken() {
    const token = Array.from(crypto.getRandomValues(new Uint8Array(32)),
      (byte) => byte.toString(16).padStart(2, "0"),
    ).join("");
    change({ device_token: token });
  }
  return (
    <section className="identity-block admin-service-form">
      <h2>{t("电视订阅", "TVBox subscription")}</h2>
      <p>{t("让电视或机顶盒通过 TVBox 使用站点的影视源。", "Let a TV or streaming box access the site's playback sources in TVBox.")}</p>
      <fieldset disabled={!config}>
        <legend>{t("订阅设置", "Subscription settings")}</legend>
        <label className="check-label">
          <input type="checkbox" checked={settings?.enabled === true}
            onChange={(e) => change({ enabled: e.target.checked })} />
          {t("启用电视订阅", "Enable TVBox subscription")}
        </label>
        <label>
          {t("电视可访问的站点地址", "Site URL your TV can reach")}
          <TextInput type="url" value={field(settings?.public_url)} placeholder={localOnly ? "http://192.168.1.20:3000" : location.origin}
            onChange={(e) => change({ public_url: e.target.value })} autoCapitalize="none" spellCheck={false} aria-describedby={addressHelp} />
        </label>
        <small id={addressHelp}>{t(
          "填写电视能打开的局域网 IP 和端口，或可访问的域名。例如 http://192.168.1.20:3000。",
          "Enter a LAN IP address and port, or a hostname your TV can reach, such as http://192.168.1.20:3000.",
        )}</small>
        {!localOnly && <Button type="button" className="secondary" onPress={() => change({ public_url: location.origin })}>
          {t("使用当前站点地址", "Use current site URL")}
        </Button>}
        <label>
          {t("设备令牌", "Device token")}
          <TextInput type={showToken ? "text" : "password"} value={field(settings?.device_token)} maxLength={160}
            autoComplete="off" spellCheck={false} onChange={(e) => change({ device_token: e.target.value })} />
        </label>
        <div className="inline-actions">
          <Button type="button" className="secondary" onPress={generateToken}>
            {t("生成设备令牌", "Generate device token")}
          </Button>
          <Button type="button" className="secondary" disabled={!field(settings?.device_token)}
            onPress={() => setShowToken(!showToken)}>
            {showToken ? t("隐藏令牌", "Hide token") : t("显示令牌", "Show token")}
          </Button>
        </div>
        <small>{t("保存新令牌后，电视需使用新订阅地址。", "Saving a new token requires updating the subscription URL on your TV.")}</small>
        <label>
          {t("绑定账号", "Bind to an account")}
          <select value={username} disabled={!accounts.data} onChange={(e) => change({ username: e.target.value || null })}>
            <option value="">{t("不绑定账号", "No account binding")}</option>
            {username && !active.some((account) => account.username === username) && (
              <option value={username} disabled>{username}</option>
            )}
            {active.map((account) => <option key={account.username}>{account.username}</option>)}
          </select>
        </label>
        <small>{t("绑定后，电视使用该账号的片源权限。", "A linked TV uses this account's source permissions.")}</small>
        {accounts.isError && <Problem retry={accounts.refetch}>{t("无法读取账号。", "Could not load accounts.")}</Problem>}
      </fieldset>
    </section>
  );
}

function DiscoveryPage({ id, user, title, settings, disabled, update }: {
  id: string; user: string; title: string; settings?: Config; disabled: boolean; update: (fields: Config) => void;
}) {
  const t = useText();
  const page = useApi<{ page: string }>(`/api/plugins/${id}/admin-page`);
  if (page.isPending) return null;
  if (!page.data?.page) return <Problem retry={page.refetch}>{t("无法加载插件页面。", "Could not load plugin page.")}</Problem>;
  const ai = id === "ai-recommend";
  const enabled = settings?.enabled === true || (!ai && settings?.enabled === undefined);
  return <PluginPage plugin={{ id, page: page.data.page, kind: "metadata", enabled: true }} user={user} title={title}
    state={{ disabled, enabled, ...(ai && { model: field(settings?.model), apiUrl: field(settings?.apiUrl) }) }}
    onCall={async (method, params) => {
      const fields = params as Config;
      if (disabled || method !== "discovery.edit" || typeof fields?.enabled !== "boolean" ||
        (ai && (typeof fields.model !== "string" || typeof fields.apiUrl !== "string"))) throw new Error("Invalid draft");
      update({ enabled: fields.enabled, ...(ai && { model: fields.model, apiUrl: fields.apiUrl }) });
    }} />;
}

export function DiscoverySettings({ user, config, edit, disabled, actions }: Props & {
  user: string;
  config: Config;
  disabled: boolean;
  actions: ReactNode;
}) {
  const t = useText();
  const keyLabel = t("API 密钥", "API key");
  const services = [
    {
      id: "douban", label: t("豆瓣", "Douban"), icon: BookOpen, group: "DoubanConfig",
      toggle: null,
      inputs: [["cookies", t("豆瓣 Cookie", "Douban cookie"), "password"]],
    },
    {
      id: "tmdb", label: "TMDB", icon: Film, group: "SiteConfig",
      toggle: null,
      inputs: [["TMDBApiKey", keyLabel, "password"]],
    },
    {
      id: "youtube", label: "YouTube", icon: SquarePlay, group: "YouTubeConfig",
      toggle: t("启用 YouTube", "Enable YouTube"),
      inputs: [["apiKey", keyLabel, "password"]],
    },
    {
      id: "ai", label: t("AI 推荐", "AI recommendations"), icon: Sparkles, group: "AIRecommendConfig",
      toggle: null,
      inputs: [
        ["apiKey", keyLabel, "password"],
      ],
    },
  ] as const;
  return (
    <div className="admin-settings-section">
      <SettingsTabs compact label={t("发现服务分类", "Discovery services categories")}
        defaultSelectedKey="douban" items={services}>
        {services.map(({ id, label, group, toggle, inputs }) => {
          const settings = config[group] as Config | undefined;
          function change(key: string, value: unknown) {
            edit({ ...config, [group]: { ...settings, [key]: value } });
          }
          return (
            <TabPanel key={id} id={id} shouldForceMount>
              {(id === "douban" || id === "ai") && <DiscoveryPage id={id === "ai" ? "ai-recommend" : "douban-catalog"}
                user={user} title={label} settings={settings} disabled={disabled}
                update={fields => edit({ ...config, [group]: { ...settings, ...fields } })} />}
              <fieldset className="admin-settings-fields" disabled={disabled}>
                {toggle && <label className="check-label">
                  <input type="checkbox" checked={settings?.enabled === true}
                    onChange={(event) => change("enabled", event.target.checked)} />
                  {toggle}
                </label>}
                {inputs.map(([key, label, type]) => (
                  <label key={key}>
                    {label}
                    <TextInput type={type} value={field(settings?.[key])} autoCapitalize="none"
                      autoComplete="off" spellCheck={false} onChange={(event) => change(key, event.target.value)} />
                  </label>
                ))}
              </fieldset>
              <AdminDiscoveryChecks config={config} provider={id} disabled={disabled} />
            </TabPanel>
          );
        })}
      </SettingsTabs>
      {actions}
    </div>
  );
}
