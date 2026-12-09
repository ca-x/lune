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
  "nas-library": ["局域网媒体库", "NAS library"],
  "magnet-player": ["磁力播放", "Magnet player"],
  "watch-together": ["一起看", "Watch together"],
  "hls-ad-filter": ["HLS 去广告", "HLS ad filter"],
  "hls-ad-fingerprint": ["自动学习广告指纹", "Learn ad fingerprints automatically"],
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
    case "parental-control": return owner ? "/parental-control" : undefined;
    case "remote-backup": return owner && plugin.enabled ? "/admin?section=backup" : undefined;
    case "nas-library": return owner && plugin.enabled ? "/nas?section=connections" : undefined;
    case "qbittorrent":
    case "openlist": return owner && plugin.enabled ? `/downloads?tab=${plugin.id}` : undefined;
    case "server-video-download": return plugin.enabled ? "/downloads" : undefined;
    case "xiaoya": return owner && plugin.enabled ? "/admin?section=sources&sourcesTab=add" : undefined;
    case "dropbox":
    case "pan123": return plugin.enabled ? `/${plugin.id}` : undefined;
    default: return undefined;
  }
}

function SmartSourceSettings({ user, enabled, id, labelledBy }: {
  user: string; enabled: boolean; id: string; labelledBy: string;
}) {
  const t = useText();
  const parallel = useParallelSources();
  const mirrors = useDefaultSegmentMirrors(user);
  const mode = useProbeMode();
  const mirrorSupport = useMirrorSupport();
  const parallelStatus = !enabled
    ? t("开启智能选源后生效。", "Takes effect when smart source selection is on.")
    : mode !== "desktop"
      ? t("当前设备或网络使用省流选源策略。", "This device or connection uses a low-data selection strategy.")
      : undefined;
  const mirrorStatus = mirrorSupport === "low-data"
    ? t("当前网络为省流或 2G，镜像已暂停。", "Mirrors are paused on Data Saver or 2G connections.")
    : mirrorSupport === "unsupported"
      ? t("当前浏览器不支持镜像播放所需的媒体能力。", "This browser lacks the media support needed for mirror playback.")
      : undefined;
  const choices = [
    {
      key: "parallel",
      name: t("并行准备候选片源", "Prepare sources in parallel"),
      description: t("桌面端遇到慢源时，最多同时准备 4 个候选，可能多用流量。",
        "Prepare up to four candidates when a source is slow on desktop. This may use more data."),
      status: parallelStatus,
      selected: parallel,
      change: setParallelSources,
    },
    {
      key: "mirrors",
      name: t("默认使用已验证分段镜像", "Use verified segment mirrors by default"),
      description: t("适用于站长已配置 SHA-256 分段校验的 HLS 剧集。可在播放器的「播放」或「视频下载」中单独选择。",
        "Available for HLS episodes with SHA-256 segment verification set up by the site owner. Choose a route per episode in Playback or Video downloads."),
      status: mirrorStatus,
      selected: mirrors,
      change: (value: boolean) => setDefaultSegmentMirrors(user, value),
    },
  ];
  return (
    <div id={id} role="group" aria-labelledby={labelledBy} className="smart-source-settings">
      <p>{t("这些偏好保存在当前浏览器。", "These preferences are saved in this browser.")}</p>
      {choices.map(({ key, name, description, status, selected, change }) => (
        <Switch className="plugin-toggle" key={key} isSelected={selected} onChange={change}
          aria-labelledby={`${id}-${key}-label`} aria-describedby={`${id}-${key}-hint`}>
          <span className="plugin-label">
            <span id={`${id}-${key}-label`}>{name}</span>
            <small id={`${id}-${key}-hint`}>{description}{status && <> {status}</>}</small>
          </span>
          <span className="plugin-switch" aria-hidden="true"><i /></span>
        </Switch>
      ))}
    </div>
  );
}

function PluginRow({ plugin, user, fingerprint }: { plugin: Plugin; user: string; fingerprint?: Plugin }) {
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
  const learning = plugin.id === "hls-ad-fingerprint";
  const info = plugin.id === "ai-recommend";
  const smart = plugin.id === "smart-source";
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
          aria-describedby={learning ? `${id}-hint` : undefined}
        >
          {!actions && <span className="plugin-label">
            <span id={id}>{label}</span>
            {learning && <small id={`${id}-hint`}>{t("开启 HLS 去广告后，自动识别跨作品重复的插播。", "With the HLS ad filter on, learn recurring inserts across titles.")}</small>}
          </span>}
          {pending && (!actions || smart) && (
            <small className="plugin-saving" aria-hidden="true">
              {t("保存中…", "Saving…")}
            </small>
          )}
          <span className="plugin-switch" aria-hidden="true"><i /></span>
        </Switch>
      </div>
      {smart && (showSmartSettings ? (
        <SmartSourceSettings user={user} enabled={plugin.enabled} id={`${id}-settings`} labelledBy={id} />
      ) : <div id={`${id}-settings`} hidden />)}
      {fingerprint && <ul className="plugin-suboptions" aria-labelledby={id}>
        <PluginRow plugin={fingerprint} user={user} />
      </ul>}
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
  const fingerprint = list.data?.plugins.find((plugin) => plugin.id === "hls-ad-fingerprint");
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
        <Empty title={t("暂无可用插件", "No plugins available")} />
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
                  <PluginRow key={plugin.id} user={user} plugin={plugin} fingerprint={plugin.id === "hls-ad-filter" ? fingerprint : undefined} />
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
