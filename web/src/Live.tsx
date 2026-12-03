import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import {
  ArrowLeft,
  Check,
  ChevronLeft,
  ChevronRight,
  ListVideo,
  Radio,
  Search,
  Star,
} from "lucide-react";
import { usePluginSources } from "./plugins";
import { query, useApi, message, safeMedia } from "./api";
import { Button, Empty, More, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import { useText } from "./preferences";
import Media from "./media";
import ProgrammeGuide from "./LiveProgramme";
import { useLiveFavorites } from "./useLiveFavorites";
import "./live.css";
type Channel = {
  id: string;
  tvgId: string;
  favoriteKey: string;
  name: string;
  group: string;
  url: string;
  playback_url?: string;
  logo: string;
};
function ChannelMark({ channel }: { channel: Channel }) {
  const [failed, setFailed] = useState("");
  const logo = safeMedia(channel.logo);
  return (
    <span className="channel-mark" aria-hidden="true">
      {logo && failed !== logo ? (
        <img
          src={logo}
          loading="lazy"
          decoding="async"
          alt=""
          onError={() => setFailed(logo)}
        />
      ) : (
        <Radio size={21} strokeWidth={1.7} />
      )}
    </span>
  );
}

export default function Live() {
  const t = useText(),
    nav = useNavigate(),
    location = useLocation();
  const [params, setParams] = useSearchParams(),
    [term, setTerm] = useState(""),
    [group, setGroup] = useState(""),
    [favoritesOnly, setFavoritesOnly] = useState(false),
    [limit, setLimit] = useState(60);
  const directory = useRef<HTMLElement>(null),
    favoriteFilter = useRef<HTMLButtonElement>(null),
    picks = useRef<HTMLDivElement>(null),
    heading = useRef<HTMLHeadingElement>(null),
    lastChannel = useRef(""),
    toPlayer = useRef(false),
    continueOn = useRef(""),
    media = useRef<HTMLVideoElement | null>(null);
  const setMedia = useCallback((element: HTMLVideoElement | null) => {
    media.current = element;
  }, []);
  const sources = usePluginSources("iptv"),
    source =
      sources.data?.find((s) => s.key === params.get("source")) ||
      sources.data?.[0];
  const favorites = useLiveFavorites(!!source);
  const listing = useApi<{ data: Channel[] }>(
      query("/api/live/channels", { source: source?.key }),
      !!source,
    ),
    channels = listing.data?.data || [],
    index = channels.findIndex((c) => c.id === params.get("channel")),
    current = channels[index],
    groups = [...new Set(channels.map((c) => c.group).filter(Boolean))],
    matches = channels.filter(
      (c) =>
        (!group || c.group === group) &&
        (!favoritesOnly || favorites.selected.has(c.favoriteKey)) &&
        c.name.toLowerCase().includes(term.trim().toLowerCase()),
    );
  const groupName = (value: string) =>
    value === "无分组"
      ? t("未分组", "Ungrouped")
      : value === "默认分组"
        ? t("默认分组", "Default group")
        : value;
  const showDirectory = () => {
    const el = directory.current;
    el?.focus({ preventScroll: true });
    el?.scrollIntoView({ block: "start" });
  };
  useEffect(() => {
    if (current) {
      lastChannel.current = current.id;
      if (toPlayer.current) {
        heading.current?.focus({ preventScroll: true });
        window.scrollTo(0, 0);
      }
    } else if (lastChannel.current && directory.current) {
      const channel =
        document.getElementById(`live-channel-${lastChannel.current}`) ??
        directory.current;
      channel.focus({ preventScroll: true });
      channel.scrollIntoView({ block: "nearest" });
      lastChannel.current = "";
      continueOn.current = "";
    }
    toPlayer.current = false;
  }, [current?.id]);
  function tune(channel: Channel, focusPlayer: boolean) {
    if (!source) return;
    if (channel.id === current?.id) {
      if (focusPlayer) {
        heading.current?.focus({ preventScroll: true });
        window.scrollTo(0, 0);
      }
      return;
    }
    toPlayer.current = focusPlayer;
    continueOn.current =
      media.current && !media.current.paused ? channel.id : "";
    setParams(
      { source: source.key, channel: channel.id },
      {
        replace: !!current,
        state: {
          liveDirectory: !current || location.state?.liveDirectory === true,
        },
      },
    );
  }
  function moveChannelFocus(event: KeyboardEvent<HTMLButtonElement>) {
    const up = event.key === "ArrowUp";
    if (
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      (!up && event.key !== "ArrowDown")
    )
      return;
    const buttons = Array.from(
      picks.current?.querySelectorAll<HTMLButtonElement>(".channel-pick") ?? [],
    );
    const index = buttons.indexOf(event.currentTarget);
    const next = buttons[index + (up ? -1 : 1)];
    if (next) {
      event.preventDefault();
      next.focus();
    }
  }
  if (favorites.accountChanged)
    return (
      <Problem retry={() => window.location.reload()}>
        {t(
          "当前账号已切换，请刷新页面。",
          "The active account changed. Refresh the page.",
        )}
      </Problem>
    );
  return (
    <div className="live-page">
      <header className="page-intro live-intro">
        {current ? (
          <button
            className="live-back"
            type="button"
            onClick={() => {
              if (location.state?.liveDirectory) nav(-1);
              else if (source)
                setParams({ source: source.key }, { replace: true });
            }}
          >
            <ArrowLeft size={16} aria-hidden="true" />
            {t("返回频道", "Back to channels")}
          </button>
        ) : (
          <h1>{t("电视直播", "Live TV")}</h1>
        )}
        <div className="live-source-actions">
          <More to="/live-sources">
            {t("管理直播源", "Manage live TV sources")}
          </More>
          {source && (
            <label className="live-source">
              {t("直播源", "Live source")}
              <select
                value={source.key}
                onChange={(e) => {
                  setGroup("");
                  setTerm("");
                  setLimit(60);
                  lastChannel.current = "";
                  continueOn.current = "";
                  setParams({ source: e.target.value });
                }}
              >
                {sources.data?.map((s) => (
                  <option key={s.key} value={s.key}>
                    {s.name}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
      </header>
      {sources.isPending || (!sources.isError && source && listing.isPending) ? (
        <section className="live-directory" aria-label={t("频道", "Channels")}>
          <div className="channel-heading"><h2>{t("频道", "Channels")}</h2></div>
          <ListSkeleton className="channels" count={8} label={t("正在加载频道…", "Loading channels…")} />
        </section>
      ) : sources.isError ? (
        <Problem retry={() => sources.refetch()}>
          {message(sources.error)}
        </Problem>
      ) : !source && sources.available ? (
        <Empty title={t("直播源均已停用", "All live TV sources are off")} />
      ) : !source ? (
        <Empty
          title={t("暂无直播源", "No live sources")}
          hint={t(
            "添加直播订阅后，可在这里收看频道。",
            "Add a live subscription to watch channels here.",
          )}
        />
      ) : listing.isError && !listing.data ? (
        <Problem retry={() => listing.refetch()}>
          {message(listing.error)}
        </Problem>
      ) : (
        <div className={`live-layout${current ? " with-player" : ""}`}>
          {current && (
            <section
              className="live-player"
              aria-labelledby="current-channel-title"
            >
              <h1
                id="current-channel-title"
                ref={heading}
                tabIndex={-1}
                aria-live="polite"
                aria-atomic="true"
              >
                {current.name}
              </h1>
              <Media
                key={`${source.key}/${current.id}`}
                url={current.url}
                relay={current.playback_url}
                live
                title={current.name}
                autoplay={continueOn.current === current.id}
                onElement={setMedia}
              />
              <nav
                className="channel-controls"
                aria-label={t("切换频道", "Channel controls")}
              >
                <button type="button" onClick={showDirectory}>
                  <ListVideo size={18} aria-hidden="true" />
                  {t("选台", "Channel list")}
                </button>
                {channels.length > 1 && (
                  <>
                    <button
                      type="button"
                      onClick={() =>
                        tune(
                          channels[
                            (index + channels.length - 1) % channels.length
                          ],
                          false,
                        )
                      }
                    >
                      <ChevronLeft size={18} aria-hidden="true" />
                      {t("上一台", "Previous")}
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        tune(channels[(index + 1) % channels.length], false)
                      }
                    >
                      {t("下一台", "Next")}
                      <ChevronRight size={18} aria-hidden="true" />
                    </button>
                  </>
                )}
              </nav>
              <ProgrammeGuide
                key={`${source.key}-${current.id}`}
                source={source.key}
                guideId={current.tvgId || current.name}
              />
            </section>
          )}
          <section
            className="live-directory"
            ref={directory}
            tabIndex={-1}
            aria-labelledby="channel-heading"
          >
            <div className="channel-heading">
              <h2 id="channel-heading">{t("频道", "Channels")}</h2>
              <span>
                {t(
                  `${matches.length} 个频道`,
                  `${matches.length} ${matches.length === 1 ? "channel" : "channels"}`,
                )}
              </span>
            </div>
            <div className="channel-filters">
              <label className="channel-searchbox">
                <Search size={17} aria-hidden="true" />
                <input
                  type="search"
                  aria-label={t("搜索频道", "Search channels")}
                  placeholder={t("搜索频道", "Search channels")}
                  value={term}
                  onChange={(e) => {
                    setTerm(e.target.value);
                    setLimit(60);
                  }}
                />
              </label>
              <button
                type="button"
                className="channel-favorites-filter secondary"
                ref={favoriteFilter}
                aria-pressed={favoritesOnly}
                disabled={!favorites.status.data}
                onClick={() => {
                  setFavoritesOnly((value) => !value);
                  setLimit(60);
                }}
              >
                <Star size={16} aria-hidden="true" />
                {t("收藏", "Favorites")}
              </button>
              {!!groups.length && (
                <select
                  aria-label={t("分组", "Group")}
                  value={group}
                  onChange={(e) => {
                    setGroup(e.target.value);
                    setLimit(60);
                  }}
                >
                  <option value="">{t("全部分组", "All groups")}</option>
                  {groups.map((g) => (
                    <option key={g} value={g}>
                      {groupName(g)}
                    </option>
                  ))}
                </select>
              )}
            </div>
            {favorites.status.isError && !favorites.status.data ? (
              <Problem retry={() => void favorites.status.refetch()}>
                {t(
                  "暂时无法读取频道收藏。",
                  "Could not load your favorite channels.",
                )}
              </Problem>
            ) : (
              Boolean(favorites.error) && (
                <Problem>
                  {t(
                    "无法确认收藏更改，请查看当前状态后再试。",
                    "Could not confirm the favorite change. Check the current state before trying again.",
                  )}
                </Problem>
              )
            )}
            {listing.isRefetchError && <Problem retry={() => listing.refetch()}>{message(listing.error)}</Problem>}
            <div className="channel-viewport">
              <div className="channels" ref={picks}>
                {matches.slice(0, limit).map((c) => {
                  const saved = favorites.selected.has(c.favoriteKey);
                  const pending = favorites.saving.has(c.favoriteKey);
                  const chosen = current?.id === c.id;
                  return (
                    <div
                      className={chosen ? "channel-row chosen" : "channel-row"}
                      key={c.id}
                    >
                      <button
                        type="button"
                        id={`live-channel-${c.id}`}
                        aria-pressed={chosen}
                        className="channel-pick"
                        onClick={() => tune(c, true)}
                        onKeyDown={moveChannelFocus}
                      >
                        <ChannelMark channel={c} />
                        <span className="channel-text">
                          <strong>{c.name}</strong>
                          {c.group && <small>{groupName(c.group)}</small>}
                        </span>
                        {chosen && <Check size={17} aria-hidden="true" />}
                      </button>
                      {favorites.status.data && (
                        <button
                          type="button"
                          className="channel-favorite"
                          aria-label={t(`收藏 ${c.name}`, `Favorite ${c.name}`)}
                          aria-pressed={saved}
                          aria-disabled={pending}
                          onClick={(event) => {
                            if (pending) return;
                            const button = event.currentTarget;
                            void favorites
                              .change(c.favoriteKey, !saved)
                              .then((changed) => {
                                if (
                                  changed &&
                                  saved &&
                                  favoritesOnly &&
                                  (document.activeElement === button ||
                                    (!button.isConnected &&
                                      document.activeElement === document.body))
                                )
                                  favoriteFilter.current?.focus();
                              });
                          }}
                        >
                          <Star size={18} aria-hidden="true" />
                        </button>
                      )}
                    </div>
                  );
                })}
              </div>
              {matches.length > limit && (
                <div className="pagination">
                  <Button
                    className="secondary"
                    onPress={() => setLimit((n) => n + 60)}
                  >
                    {t("更多频道", "More channels")} (
                    {Math.min(60, matches.length - limit)})
                  </Button>
                </div>
              )}
              {!matches.length && (
                <Empty
                  title={
                    favoritesOnly &&
                    !channels.some((channel) =>
                      favorites.selected.has(channel.favoriteKey),
                    )
                      ? t(
                          "这个直播源还没有收藏频道",
                          "No favorites in this live source yet",
                        )
                      : channels.length
                        ? t("没有匹配的频道", "No matching channels")
                        : t("暂无频道", "No channels available")
                  }
                />
              )}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
