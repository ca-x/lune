import { useId, useRef, useState } from "react";
import { Switch } from "react-aria-components";
import { Link } from "react-router-dom";
import { Clapperboard, Database, Image, SlidersHorizontal } from "lucide-react";
import { client, message, type Session } from "./api";
import {
  setPluginEnabled,
  usePlugins,
  playbackSourceType,
  type Plugin,
  type PluginKind,
} from "./plugins";
import { useText } from "./preferences";
import { Empty, Problem, Waiting } from "./ui";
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
  "douban-data": ["豆瓣资料加速", "Douban data acceleration"],
  "douban-image": ["豆瓣图片加速", "Douban image acceleration"],
  "bangumi-data": ["番组计划资料加速", "Bangumi data acceleration"],
  "bangumi-image": ["番组计划图片加速", "Bangumi image acceleration"],
  "nas-library": ["局域网媒体库", "NAS library"],
  "magnet-player": ["磁力播放", "Magnet player"],
  "watch-together": ["一起看", "Watch together"],
  "ai-recommend": ["AI 观影推荐", "AI recommendations"],
  "resource-search": ["资源搜索", "Resource search"],
  "qbittorrent": ["qBittorrent 远程下载", "qBittorrent downloads"],
  "remote-backup": ["远程备份与恢复", "Remote backup and restore"],
  "douban-catalog": ["豆瓣片单与影片资料", "Douban lists and metadata"],
  "smart-source": ["智能选源", "Smart source selection"],
  "bing-wallpaper": ["必应每日壁纸", "Bing daily wallpaper"],
};
function PluginRow({ plugin, user }: { plugin: Plugin; user: string }) {
  const t = useText(),
    id = useId(),
    owner = client.getQueryData<Session>(["/api/session"])?.role === "owner",
    busy = useRef(false);
  const [pending, setPending] = useState(false),
    [error, setError] = useState<unknown>(),
    [saved, setSaved] = useState(false);
  const prefix = plugin.id.split(":")[0];
  const label = fixed[plugin.id]
    ? t(...fixed[plugin.id])
    : plugin.name || plugin.id.slice(prefix.length + 1);
  async function toggle(next: boolean) {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    setSaved(false);
    setError(undefined);
    try {
      await setPluginEnabled(user, plugin.id, next);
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
      <Switch
        className="plugin-toggle"
        name={plugin.id}
        isSelected={plugin.enabled}
        isReadOnly={pending}
        onChange={toggle}
        aria-labelledby={id}
      >
        <span className="plugin-label">
          <span id={id}>{label}</span>
        </span>
        {pending && (
          <small className="plugin-saving" aria-hidden="true">
            {t("保存中…", "Saving…")}
          </small>
        )}
        <span className="plugin-switch" aria-hidden="true">
          <i />
        </span>
      </Switch>
      {plugin.id === "ai-recommend" && (
        <p className="plugin-description">
          {t("站点配置 AI 服务后，观影推荐会出现在「发现」。", "AI picks appear in Discover when the site has configured its AI service.")}
          {owner && <> <Link to="/admin?section=discovery">{t("配置 AI 服务", "Configure AI service")}</Link></>}
        </p>
      )}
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
  const entries = list.data?.plugins.filter((plugin) => !playbackSourceType(plugin.id)) ?? [];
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
      {list.isPending ? (
        <Waiting />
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
                  <PluginRow key={plugin.id} user={user} plugin={plugin} />
                ))}
              </ul>
            </section>
          );
        })
      )}
    </div>
  );
}
