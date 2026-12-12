import { useId, useRef, useState } from "react";
import { Button, Dialog, DialogTrigger, Popover, Switch, TabPanel } from "react-aria-components";
import { Link, useSearchParams } from "react-router-dom";
import { Clapperboard, Database, Image, Info, PackageSearch, Settings, SlidersHorizontal } from "lucide-react";
import { client, message, type Session } from "./api";
import { cloudDriveNames } from "./cloudDriveChannels";
import {
  setPluginEnabled,
  usePlugins,
  playbackSourceType,
  type Plugin,
  type PluginKind,
} from "./plugins";
import { useText } from "./preferences";
import { useMirrorSupport, useProbeMode } from "./smartSources";
import {
  setDefaultSegmentMirrors, setParallelSources,
  useDefaultSegmentMirrors, useParallelSources,
} from "./player-tools/parallel";
import { parentalLogin } from "./sessionScope";
import { ListSkeleton } from "./ListSkeleton";
import PluginMarket from "./PluginMarket";
import PluginPage from "./PluginPage";
import SettingsTabs from "./SettingsTabs";
import { Empty, Problem } from "./ui";
import "./plugins.css";

const groups = [
  {
    kind: "playback",
    label: ["媒体播放", "Media playback"],
    Icon: Clapperboard,
  },
  {
    kind: "metadata",
    label: ["资料与图片", "Data and images"],
    Icon: Database,
  },
  {
    kind: "tool",
    label: ["工具", "Tools"],
    Icon: SlidersHorizontal,
  },
  { kind: "appearance", label: ["外观", "Appearance"], Icon: Image },
] as const;
const fixed: Record<string, readonly [string, string]> = {
  ...cloudDriveNames,
  "douban-data": ["豆瓣资料加速", "Douban data acceleration"],
  "douban-image": ["豆瓣图片加速", "Douban image acceleration"],
  "bangumi-data": ["番组计划资料加速", "Bangumi data acceleration"],
  "bangumi-image": ["番组计划图片加速", "Bangumi image acceleration"],
  "content-source": ["小果视频源", "Xiaoguo Video Sources"],
  "nas-library": ["本地片库", "Local library"],
  "magnet-player": ["磁力播放", "Magnet player"],
  "watch-together": ["一起看", "Watch together"],
  "hls-ad-filter": ["HLS 去广告", "HLS ad filter"],
  "parental-control": ["家长控制", "Parental controls"],
  "ai-recommend": ["AI 观影推荐", "AI recommendations"],
  "resource-search": ["资源搜索", "Resource search"],
  "qbittorrent": ["qBittorrent 远程下载", "qBittorrent downloads"],
  "openlist": ["OpenList 影库与离线下载", "OpenList library and downloads"],
  "server-video-download": ["服务器视频下载", "Server video downloads"],
  "xiaoya": ["小雅影库", "Xiaoya library"],
  "remote-backup": ["远程备份与恢复", "Remote backup and restore"],
  "douban-catalog": ["豆瓣片单与影片资料", "Douban lists and metadata"],
  "smart-source": ["智能选源", "Smart source selection"],
  "bing-wallpaper": ["必应每日壁纸", "Bing daily wallpaper"],
};
function settingsPath(plugin: Plugin, owner: boolean) {
  switch (plugin.id) {
    case "ai-recommend": return owner ? "/admin?section=discovery" : undefined;
    case "douban-catalog": return owner ? "/admin?section=discovery" : undefined;
    case "douban-data":
    case "douban-image":
    case "bangumi-data":
    case "bangumi-image": return "/play-stats?section=settings";
    case "magnet-player": return plugin.enabled ? "/magnet" : undefined;
    case "resource-search": return "/resources?tab=settings";
    case "hls-ad-filter": return "/hls-ad-filter";
    case "parental-control": return owner ? "/parental-control" : undefined;
    case "remote-backup": return owner && plugin.enabled ? "/admin?section=backup" : undefined;
    case "content-source": return plugin.enabled ? "/content-source" : undefined;
    case "nas-library": return owner && plugin.enabled ? "/nas?section=connections" : undefined;
    case "qbittorrent":
    case "openlist": return owner && plugin.enabled ? `/downloads?tab=${plugin.id}` : undefined;
    case "server-video-download": return plugin.enabled ? "/downloads?tab=cache" : undefined;
    case "xiaoya": return owner && plugin.enabled ? "/admin?section=sources&sourcesTab=add" : undefined;
    case "dropbox":
    case "pan123": return plugin.enabled ? `/${plugin.id}` : undefined;
    default: return undefined;
  }
}

function SmartSourceSettings({ user, plugin, id, labelledBy }: {
  user: string; plugin: Plugin; id: string; labelledBy: string;
}) {
  const t = useText();
  const parallel = useParallelSources();
  const mirrors = useDefaultSegmentMirrors(user);
  const mode = useProbeMode();
  const mirrorSupport = useMirrorSupport();
  async function change(method: string, params: unknown) {
    if (method !== "playback.preference" || !params || typeof params !== "object" ||
      !("value" in params) || typeof params.value !== "boolean" || !("key" in params)) throw new Error("Invalid preference");
    if (params.key === "parallel") setParallelSources(params.value);
    else if (params.key === "mirrors") setDefaultSegmentMirrors(user, params.value);
    else throw new Error("Unknown preference");
  }
  return (
    <div id={id} role="group" aria-labelledby={labelledBy} className="smart-source-settings">
      <PluginPage plugin={plugin} user={user}
        title={t("智能选源设置", "Smart source selection settings")} onCall={change}
        state={{ enabled: plugin.enabled, parallel, mirrors, mode, support: mirrorSupport }} />
    </div>
  );
}

function PluginRow({ plugin, user }: { plugin: Plugin; user: string }) {
  const t = useText(),
    id = useId(),
    owner = client.getQueryData<Session>(["/api/session"])?.role === "owner",
    busy = useRef(false);
  const [pending, setPending] = useState(false),
    [error, setError] = useState<unknown>(),
    [saved, setSaved] = useState(false);
  const [showSmartSettings, setShowSmartSettings] = useState(false);
  const prefix = plugin.id.split(":")[0];
  const label = fixed[plugin.id]
    ? t(...fixed[plugin.id])
    : plugin.name || plugin.id.slice(prefix.length + 1);
  const info = plugin.id === "ai-recommend";
  const smart = plugin.id === "smart-source" && !!plugin.page;
  const settings = settingsPath(plugin, owner);
  const actions = info || !!settings || smart;
  const settingsLabel = t(`${label}设置`, `${label} settings`);
  const description = t(
    "站长配置 AI 服务后，启用此插件即可在「发现」查看观影推荐。",
    "Once the site owner configures the AI service, turn on this plugin to see recommendations in Discover.",
  );
  async function toggle(next: boolean) {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    setSaved(false);
    setError(undefined);
    try {
      await setPluginEnabled(user, plugin.id, next);
      if (plugin.id === "parental-control") void client.invalidateQueries({ queryKey: [parentalLogin] });
      setSaved(true);
    } catch (err) {
      setError(err);
    } finally {
      busy.current = false;
      setPending(false);
    }
  }
  return (
    <li className="plugin-row">
      <div className={actions ? "plugin-row-actions" : undefined}>
        {actions && (
          <>
            <span id={id} className="plugin-label">{label}</span>
            {info && (
              <DialogTrigger>
                <Button className="icon-btn plugin-action" aria-label={t("关于 AI 观影推荐", "About AI recommendations")}>
                  <Info size={17} aria-hidden />
                </Button>
                <Popover className="plugin-tip" placement="bottom end" offset={6}>
                  <Dialog aria-label={t("关于 AI 观影推荐", "About AI recommendations")}>
                    <p>{description}</p>
                  </Dialog>
                </Popover>
              </DialogTrigger>
            )}
            {settings && (
              <Link to={settings} className="icon-btn plugin-action" aria-label={settingsLabel} title={settingsLabel}>
                <Settings size={17} aria-hidden />
              </Link>
            )}
            {smart && (
              <button type="button" className="plugin-settings-toggle" aria-label={settingsLabel}
                aria-expanded={showSmartSettings} aria-controls={`${id}-settings`}
                onClick={() => setShowSmartSettings(!showSmartSettings)}>
                <Settings size={16} aria-hidden />
                {t("设置", "Settings")}
              </button>
            )}
          </>
        )}
        <Switch
          className="plugin-toggle"
          name={plugin.id}
          isSelected={plugin.enabled}
          isReadOnly={pending}
          onChange={toggle}
          aria-labelledby={id}
        >
          {!actions && <span className="plugin-label" id={id}>{label}</span>}
          {pending && (!actions || smart) && (
            <small className="plugin-saving" aria-hidden="true">
              {t("保存中…", "Saving…")}
            </small>
          )}
          <span className="plugin-switch" aria-hidden="true"><i /></span>
        </Switch>
      </div>
      {smart && (showSmartSettings ? (
        <SmartSourceSettings user={user} plugin={plugin} id={`${id}-settings`} labelledBy={id} />
      ) : <div id={`${id}-settings`} hidden />)}
      <span className="sr-only" role="status">
        {pending
          ? t("正在保存", "Saving change")
          : saved
            ? t("设置已保存", "Change saved")
            : ""}
      </span>
      {error !== undefined && (
        <p className="plugin-error" role="alert">
          {t("未能保存更改。", "Could not save this change.")} {message(error)}
        </p>
      )}
    </li>
  );
}
function hint(kind: PluginKind, t: ReturnType<typeof useText>) {
  if (kind === "metadata")
    return t(
      "关闭加速后，仍可使用官方线路。",
      "Turn acceleration off to use the official service directly.",
    );
  if (kind === "tool")
    return t(
      "启用后，可在对应页面使用。",
      "Enabled tools are available from their respective pages.",
    );
  if (kind === "appearance")
    return t("在此浏览器的登录页图片框中显示必应当日图片。", "Show today’s Bing photo in the sign-in image panel on this browser.");
  return t("管理媒体播放功能。", "Manage media playback features.");
}
export default function PluginsPage() {
  const t = useText(),
    { list, user } = usePlugins();
  const [params, setParams] = useSearchParams();
  const owner = client.getQueryData<Session>(["/api/session"])?.role === "owner";
  const entries = list.data?.plugins.filter((plugin) => plugin.id !== "hls-ad-fingerprint" && !playbackSourceType(plugin.id) && (plugin.id !== "parental-control" || owner)) ?? [];
  return (
    <div className="plugin-page">
      <header className="page-intro">
        <div>
          <h1>{t("插件", "Plugins")}</h1>
          <p>
            {t(
              "为你的账号管理媒体播放功能、资料加速和工具。",
              "Manage media playback, acceleration and tools for your account.",
            )}
          </p>
        </div>
      </header>
      <SettingsTabs compact label={t("插件", "Plugins")} items={[
        { id: "settings", label: t("插件设置", "Plugin settings"), icon: SlidersHorizontal },
        { id: "market", label: t("插件市场", "Plugin market"), icon: PackageSearch },
      ]} selectedKey={params.get("tab") === "market" ? "market" : "settings"} onSelectionChange={(tab) => {
        setParams((previous) => {
          const next = new URLSearchParams(previous);
          if (tab === "market") next.set("tab", "market");
          else next.delete("tab");
          return next;
        });
      }}>
      <TabPanel id="settings">
      {list.isPending ? (
        <ListSkeleton count={4} label={t("正在读取插件…", "Loading plugins…")} />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{message(list.error)}</Problem>
      ) : !entries.length ? (
        <Empty figure="plugins" title={t("暂无可用插件", "No plugins available")} />
      ) : (
        groups.map(({ kind, label, Icon }) => {
          const rows = entries.filter(
            (plugin) => plugin.kind === kind,
          );
          if (!rows.length) return null;
          return (
            <section
              className="plugin-group"
              key={kind}
              aria-labelledby={`plugin-${kind}`}
            >
              <header>
                <h2 id={`plugin-${kind}`}>
                  <Icon size={19} strokeWidth={1.7} aria-hidden />
                  {t(label[0], label[1])}
                </h2>
                <p>{hint(kind, t)}</p>
              </header>
              <ul>
                {rows.map((plugin) => (
                  <PluginRow key={plugin.id} user={user} plugin={plugin} />
                ))}
              </ul>
            </section>
          );
        })
      )}
      </TabPanel>
      <TabPanel id="market"><PluginMarket user={user} owner={owner} /></TabPanel>
      </SettingsTabs>
    </div>
  );
}
