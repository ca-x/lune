import { useId, useState, type ReactNode } from "react";
import { Clapperboard, Globe, Rss, Search, ShieldCheck } from "lucide-react";
import { TabPanel, type Key } from "react-aria-components";
import { useApi, type Site } from "./api";
import AdminDiscoveryChecks from "./AdminDiscoveryChecks";
import DanmuApiSettings from "./DanmuApiSettings";
import { localizedSiteName } from "./messages";
import { PersonalSubscriptionSettings } from "./PersonalSubscriptions";
import { useLang, useText, type Lang } from "./preferences";
import SettingsTabs from "./SettingsTabs";
import { TextInput } from "./ui";

type Config = Record<string, unknown>;

export default function AdminSiteSettings({ config, edit, disabled, actions }: {
  config: Config;
  edit: (value: Config) => void;
  disabled: boolean;
  actions: ReactNode;
}) {
  const t = useText();
  const lang = useLang();
  const [tab, selectTab] = useState<Key>("general");
  const [typingIn, setTypingIn] = useState<Lang | null>(null);
  const concurrencyId = useId();
  const watchedId = useId();
  const searchHelp = useId();
  const cacheBitrateId = useId();
  const cacheBitrateHelp = useId();
  const site = config.SiteConfig as Config | undefined;
  const watchedPercent = Number(site?.EpisodeWatchedPercent ?? 90);
  const netdisk = config.NetDiskConfig as Config | undefined;
  const danmu = config.DanmuApiConfig as Config | undefined;
  const cache = config.VideoCacheConfig as Config | undefined;
  const cacheAccess = useApi<Site>("/api/server-config").data?.videoCache;
  const cacheTaskLimit = cacheAccess ? cacheAccess.taskLimit : 2;
  const cacheParallelBound = cacheTaskLimit ?? Number.MAX_SAFE_INTEGER;
  const name = typeof site?.SiteName === "string" ? site.SiteName : "";
  const concurrencyProfiles = [
    { id: "low", label: t("省资源", "Low resource") },
    { id: "balanced", label: t("均衡", "Balanced") },
    { id: "high", label: t("高并发", "Higher concurrency") },
  ] as const;
  const selectedProfile = concurrencyProfiles.findIndex(({ id }) => site?.VerifiedHlsConcurrency === id);
  const concurrency = selectedProfile === -1 ? 1 : selectedProfile;

  function change(key: string, value: unknown) {
    edit({ ...config, SiteConfig: { ...site, [key]: value } });
  }
  function changeNetDisk(patch: Config) {
    edit({ ...config, NetDiskConfig: { ...netdisk, ...patch } });
  }
  function changeCache(patch: Config) {
    edit({ ...config, VideoCacheConfig: { ...cache, ...patch } });
  }

  return (
    <div className="admin-settings-section">
      <SettingsTabs compact label={t("站点配置分类", "Site settings categories")}
        selectedKey={tab} onSelectionChange={selectTab} items={[
          { id: "general", label: t("基本信息", "General"), icon: Globe },
          { id: "search", label: t("搜索", "Search"), icon: Search },
          { id: "content", label: t("内容权限", "Content access"), icon: ShieldCheck },
          { id: "playback", label: t("视频播放", "Playback"), icon: Clapperboard },
          { id: "subscriptions", label: t("个人订阅", "Personal subscriptions"), icon: Rss },
        ]}>
        <TabPanel id="general">
          <fieldset className="admin-settings-fields" disabled={disabled}>
            <label>
              {t("站点名称", "Site name")}
              <TextInput
                value={typingIn === lang ? name : localizedSiteName(name, lang)}
                onBlur={() => setTypingIn(null)}
                onChange={(event) => {
                  setTypingIn(lang);
                  change("SiteName", event.target.value);
                }}
              />
            </label>
            <label>
              {t("站点公告", "Announcement")}
              <textarea rows={3} value={String(site?.Announcement ?? "")}
                onChange={(event) => change("Announcement", event.target.value)} />
            </label>
          </fieldset>
          <div className="admin-settings-group">
            <fieldset className="admin-settings-fields" disabled={disabled}>
              <legend>{t("默认外观", "Default appearance")}</legend>
              <label>
                {t("默认片库视图", "Default library view")}
                <select value={site?.CatalogView === "posters" ? "posters" : "standard"}
                  onChange={(event) => change("CatalogView", event.target.value)}>
                  <option value="standard">{t("标准", "Standard")}</option>
                  <option value="posters">{t("海报墙", "Poster wall")}</option>
                </select>
              </label>
              <label>
                {t("默认播放页布局", "Default player layout")}
                <select value={site?.PlayerView === "compact" ? "compact" : "standard"}
                  onChange={(event) => change("PlayerView", event.target.value)}>
                  <option value="standard">{t("标准", "Standard")}</option>
                  <option value="compact">{t("简洁", "Compact")}</option>
                </select>
              </label>
            </fieldset>
          </div>
        </TabPanel>
        <TabPanel id="search" shouldForceMount>
          <fieldset className="admin-settings-fields" disabled={disabled}>
            <legend>{t("片源搜索", "Source search")}</legend>
            <label>
              {t("每个片源最多搜索页数", "Search pages per source")}
              <TextInput type="number" min="1" max="50" value={String(site?.SearchDownstreamMaxPage ?? 5)}
                onChange={(event) => {
                  const pages = Number(event.target.value);
                  if (Number.isInteger(pages) && pages >= 1 && pages <= 50) change("SearchDownstreamMaxPage", pages);
                }} />
            </label>
            <label className="check-label">
              <input type="checkbox" checked={site?.FluidSearch !== false}
                onChange={(event) => change("FluidSearch", event.target.checked)} />
              {t("逐源显示搜索结果", "Show search results as each source responds")}
            </label>
            <label className="check-label">
              <input type="checkbox" checked={site?.DiscoveryDirectSearch === true}
                onChange={(event) => change("DiscoveryDirectSearch", event.target.checked)} />
              {t("发现页直接进入影片搜索", "Open film search directly from discovery")}
            </label>
            <small>{t("开启后，发现页点击海报直接进入片库搜索；关闭时打开条目详情。",
              "When on, clicking a poster opens library search; when off, it opens the title details.")}</small>
          </fieldset>
          <div className="admin-settings-group">
            <fieldset className="admin-settings-fields" disabled={disabled}>
              <legend>{t("网盘搜索", "Cloud drive search")}</legend>
              <label className="check-label">
                <input type="checkbox" checked={netdisk?.enabled === true}
                  onChange={(event) => changeNetDisk({ enabled: event.target.checked })} />
                {t("启用网盘搜索", "Enable cloud drive search")}
              </label>
              <label>
                {t("PanSou 服务地址", "PanSou server URL")}
                <TextInput type="url" value={typeof netdisk?.pansouUrl === "string" ? netdisk.pansouUrl : ""}
                  aria-describedby={searchHelp} autoCapitalize="none" spellCheck={false}
                  onChange={(event) => changeNetDisk({ pansouUrl: event.target.value })} />
              </label>
              <small id={searchHelp}>{t("填写已部署的 PanSou 服务根地址。", "Enter the base URL of your PanSou server.")}</small>
            </fieldset>
            <AdminDiscoveryChecks config={config} provider="pansou" disabled={disabled} />
          </div>
        </TabPanel>
        <TabPanel id="content">
          <fieldset className="admin-settings-fields" disabled={disabled}>
            <label className="check-label">
              <input type="checkbox" checked={site?.ShowAdultContent === true}
                onChange={(event) => change("ShowAdultContent", event.target.checked)} />
              {t("默认允许成人片源", "Allow adult sources by default")}
            </label>
            <small>{t("用户组和账号可覆盖站点默认。", "Group and account settings can override this default.")}</small>
            <label className="check-label">
              <input type="checkbox" checked={site?.DisableYellowFilter === true}
                onChange={(event) => change("DisableYellowFilter", event.target.checked)} />
              {t("向有权限的账号显示普通片源中的成人分类", "Show adult categories from general sources to permitted accounts")}
            </label>
          </fieldset>
        </TabPanel>
        <TabPanel id="playback">
          <fieldset className="admin-settings-fields" disabled={disabled}>
            <div className="site-playback-concurrency">
              <label className="site-watched-label" htmlFor={watchedId}>{t("剧集已看完阈值", "Episode completion threshold")}<span>{watchedPercent}%</span></label>
              <input id={watchedId} type="range" min={1} max={100} step={1} value={watchedPercent}
                aria-valuetext={`${watchedPercent}%`} aria-describedby={`${watchedId}-help`}
                onChange={(event) => change("EpisodeWatchedPercent", event.target.valueAsNumber)} />
              <small id={`${watchedId}-help`}>{t("达到该进度后，观看历史优先续播下一集。仅适用于多集视频，不改变原始进度。",
                "At this percentage, history continues to the next episode. Saved positions and single videos are unchanged.")}</small>
            </div>
            <label className="check-label">
              <input type="checkbox" checked={danmu?.enabled === true} onChange={(event) => {
                edit({ ...config, DanmuApiConfig: { ...danmu, enabled: event.target.checked } });
              }} />
              {t("启用弹幕", "Enable danmu")}
            </label>
            <small>{t("启用后，普通账号可在播放器查找弹幕，并自行决定是否显示。",
              "Viewers can find comments in the player and choose whether to show them.")}</small>
            <DanmuApiSettings danmu={danmu} disabled={disabled}
              change={(patch) => edit({ ...config, DanmuApiConfig: { ...danmu, ...patch } })} />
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
            <label>
              {t("服务器缓存上限（GiB）", "Server cache limit (GiB)")}
              <input
                type="number"
                min={1}
                max={4096}
                step={1}
                value={Math.max(1, Math.round((Number(cache?.maxBytes) || 4 * 1024 ** 3) / 1024 ** 3))}
                onChange={(event) => {
                  const gib = Math.min(4096, Math.max(1, Math.round(event.target.valueAsNumber || 4)));
                  changeCache({ maxBytes: Math.round(gib * 1024 ** 3) });
                }}
              />
            </label>
            <small>{t(
              "超过上限时按最近使用淘汰未固定的缓存。",
              "When the limit is exceeded, unpinned entries are evicted by least recent use.",
            )}</small>
            <label>
              {t("缓存保留天数", "Cache retention (days)")}
              <input
                type="number"
                min={1}
                max={3650}
                step={1}
                value={Number(cache?.retentionDays) || 30}
                onChange={(event) => {
                  const days = Math.min(3650, Math.max(1, Math.round(event.target.valueAsNumber || 30)));
                  changeCache({ retentionDays: days });
                }}
              />
            </label>
            <div className="watched-cleanup">
              <strong>{t("看完后清理缓存", "Clear watched videos")}</strong>
              <small>{t(
                `达到 ${watchedPercent}% 后，从最后一次保存进度起计时。每小时检查，固定的缓存会保留。保留天数和容量上限仍然生效。`,
                `At ${watchedPercent}%, the timer starts from the last saved position. Checked hourly. Pinned videos stay. Retention and storage limits still apply.`,
              )}</small>
              {(["watchedEpisode", "watchedMovie"] as const).map(key => {
                const episode = key === "watchedEpisode";
                const rule = cache?.[key] as Config | undefined;
                const enabled = rule?.enabled === true;
                const amount = Number(rule?.amount ?? 24);
                const unit = rule?.unit === "days" ? "days" : "hours";
                const update = (patch: Config) => changeCache({ [key]: { enabled, amount, unit, ...patch } });
                return <div className="watched-rule" key={key}>
                  <label className="check-label">
                    <input type="checkbox" checked={enabled}
                      onChange={event => update({ enabled: event.target.checked, amount: amount || 24 })} />
                    {episode ? t("看完剧集后清理", "Clear watched episodes") : t("看完电影后清理", "Clear watched movies")}
                  </label>
                  {enabled && <div className="watched-delay">
                    <input type="number" min={1} max={unit === "days" ? 3650 : 87600} step={1} required
                      aria-label={episode ? t("剧集保留时长", "Episode retention") : t("电影保留时长", "Movie retention")}
                      value={amount || ""} onChange={event => update({ amount: Number(event.target.value) })} />
                    <select value={unit}
                      aria-label={episode ? t("剧集时间单位", "Episode time unit") : t("电影时间单位", "Movie time unit")}
                      onChange={event => update({ unit: event.target.value })}>
                      <option value="hours">{t("小时", "Hours")}</option>
                      <option value="days">{t("天", "Days")}</option>
                    </select>
                  </div>}
                </div>;
              })}
            </div>
            <label>
              {t("单账号并行缓存数", "Parallel caches per account")}
              <input
                type="number"
                min={1}
                max={cacheTaskLimit ?? undefined}
                step={1}
                value={Math.max(1, Math.min(cacheParallelBound, Number(cache?.maxParallelPerUser) || 1))}
                onChange={(event) => {
                  const jobs = Math.min(cacheParallelBound, Math.max(1, Math.round(event.target.valueAsNumber || 1)));
                  changeCache({ maxParallelPerUser: jobs });
                }}
              />
            </label>
            <small>{cacheTaskLimit === null ? t(
              "旗舰版不限制缓存并发，可按服务器资源设置每个账号的并发数。",
              "Ultimate has no edition limit. Set per-account concurrency to suit your server.",
            ) : t(
              `当前版本最多同时运行 ${cacheTaskLimit} 个缓存任务，其余任务排队。`,
              `This edition runs up to ${cacheTaskLimit} cache jobs at once. Additional jobs are queued.`,
            )}</small>
            <label className="check-label">
              <input
                type="checkbox"
                checked={cacheAccess?.playbackEligible === true && cache?.playbackCache !== false}
                disabled={cacheAccess?.playbackEligible !== true}
                onChange={(event) => changeCache({ playbackCache: event.target.checked })}
              />
              {t("播放时自动缓存", "Cache while playing")}
            </label>
            <small>{cacheAccess?.playbackEligible === true ? t(
              "播放剧集时自动缓存本集并预约下一集，边下边播，缓存好的片段直接从服务器读取。",
              "Playing an episode caches it and queues the next one. Cached segments play from the server while the rest download.",
            ) : t("边下边播和自动缓存需要专业版或旗舰版。", "Progressive playback and automatic caching require Professional or Ultimate.")}</small>
            <label htmlFor={cacheBitrateId}>
              {t("缓存码率", "Cache bitrate")}
              <select
                id={cacheBitrateId}
                aria-describedby={cacheBitrateHelp}
                value={["lowest", "medium", "highest"].includes(String(cache?.quality)) ? String(cache?.quality) : "medium"}
                onChange={(event) => changeCache({ quality: event.target.value })}
              >
                <option value="lowest">{t("低码率", "Low bitrate")}</option>
                <option value="medium">{t("中码率", "Medium bitrate")}</option>
                <option value="highest">{t("高码率", "High bitrate")}</option>
              </select>
            </label>
            <small id={cacheBitrateHelp}>{t(
              "仅用于后台缓存多码率 HLS；默认播放仍按带宽自动切换。",
              "Only for caching multi-bitrate HLS; default playback still switches by bandwidth.",
            )}</small>
          </fieldset>
        </TabPanel>
        <TabPanel id="subscriptions" shouldForceMount>
          <PersonalSubscriptionSettings />
        </TabPanel>
      </SettingsTabs>
      {tab !== "subscriptions" && actions}
    </div>
  );
}
