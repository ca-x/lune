import {
  useCallback,
  useMemo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
} from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import {
  ArrowLeft,
  Check,
  ChevronLeft,
  ChevronRight,
  ListVideo,
  PanelRightOpen,
  Play,
  Radio,
  Search,
  Star,
} from "lucide-react";
import { usePlugins, usePluginSources } from "./plugins";
import { query, useApi, message, safeMedia, type Source } from "./api";
import { Button, Empty, More, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import { useTabListLimit } from "./TabProgress";
import { scrollPage } from "./pageScroll";
import { useText } from "./preferences";
import IdentityDialog from "./IdentityDialog";
import Media from "./media";
import PlayerStage from "./player-tools/PlayerStage";
import ProgrammeGuide from "./LiveProgramme";
import { useLiveFavorites } from "./useLiveFavorites";
import { useLiveResume } from "./useLiveResume";
import { channelLines } from "./liveLines";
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
type ChannelPanel = "docked" | "collapsed" | "floating";
const desktopLayout = "(min-width: 60rem)";
function watchDesktopLayout(onChange: () => void) {
  const viewport = matchMedia(desktopLayout);
  viewport.addEventListener("change", onChange);
  return () => viewport.removeEventListener("change", onChange);
}
const isDesktopLayout = () => matchMedia(desktopLayout).matches;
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
    [limit, setLimit] = useTabListLimit(60),
    [panel, setPanel] = useState<ChannelPanel>("docked");
  const desktop = useSyncExternalStore(watchDesktopLayout, isDesktopLayout);
  const { user } = usePlugins();
  const directory = useRef<HTMLElement>(null),
    favoriteFilter = useRef<HTMLButtonElement>(null),
    channelViewport = useRef<HTMLDivElement>(null),
    panelToggle = useRef<HTMLButtonElement>(null),
    focusDockedToggle = useRef(false),
    heading = useRef<HTMLHeadingElement>(null),
    resumeButton = useRef<HTMLButtonElement>(null),
    returnToResume = useRef(false),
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
  const resume = useLiveResume(user, !!source);
  const channelParam = params.get("channel");
  const listing = useApi<{ data: Channel[] }>(
      query("/api/live/channels", { source: source?.key, expectedUser: user }),
      !!source,
    ),
    allLines = listing.data?.data,
    current = allLines?.find((c) => c.favoriteKey === channelParam || c.id === channelParam),
    { channels, lines } = useMemo(() => channelLines(allLines ?? [], current), [allLines, current]),
    index = current ? channels.indexOf(current) : -1,
    groups = [...new Set(channels.map((c) => c.group).filter(Boolean))],
    matches = (favoritesOnly ? allLines ?? [] : channels).filter(
      (c) =>
        (!group || c.group === group) &&
        (!favoritesOnly || favorites.selected.has(c.favoriteKey)) &&
        c.name.toLowerCase().includes(term.trim().toLowerCase()),
    );
  const lineIndex = current ? lines.indexOf(current) : -1;
  const resumeSource = sources.data?.find((s) => s.key === resume.channel?.source);
  const resumeListing = useApi<{ data: Channel[] }>(
    query("/api/live/channels", { source: resumeSource?.key, expectedUser: user }),
    !!resumeSource && !current,
  );
  const resumeChannel = resumeListing.isSuccess
    ? resumeListing.data.data.find((c) => c.favoriteKey === resume.channel?.channel)
    : undefined;
  const visibleChannels = matches.slice(0, limit);
  const pinnedChannel = current && !visibleChannels.includes(current) ? current : undefined;
  const presentation = desktop && current ? panel : "docked";
  const collapseLabel = t("收起频道列表", "Collapse channel list");
  const expandLabel = t("展开频道列表", "Expand channel list");
  const dockLabel = t("固定频道列表", "Dock channel list");
  const groupName = (value: string) =>
    value === "无分组"
      ? t("未分组", "Ungrouped")
      : value === "默认分组"
        ? t("默认分组", "Default group")
        : value;
  function openFloating(trigger: HTMLButtonElement) {
    trigger.focus({ preventScroll: true });
    setPanel("floating");
  }
  const showDirectory = (trigger: HTMLButtonElement) => {
    if (presentation === "collapsed") {
      openFloating(trigger);
      return;
    }
    const el = directory.current;
    el?.focus({ preventScroll: true });
    el?.scrollIntoView({ block: "start" });
  };
  useLayoutEffect(() => {
    if (presentation === "docked" && focusDockedToggle.current) {
      focusDockedToggle.current = false;
      panelToggle.current?.focus({ preventScroll: true });
    }
  }, [presentation]);
  useEffect(() => {
    if (panel === "floating" && (!desktop || !current)) {
      setPanel("collapsed");
      if (current) directory.current?.focus({ preventScroll: true });
    }
  }, [desktop, current?.id, panel]);
  useEffect(() => {
    if (current) {
      lastChannel.current = current.id;
      if (toPlayer.current) {
        heading.current?.focus({ preventScroll: true });
        scrollPage(0);
      }
    } else if (lastChannel.current && directory.current) {
      const channel =
        (returnToResume.current ? resumeButton.current : null) ??
        document.getElementById(`live-channel-${lastChannel.current}`) ??
        directory.current;
      channel.focus({ preventScroll: true });
      channel.scrollIntoView({ block: "nearest" });
      lastChannel.current = "";
      continueOn.current = "";
      returnToResume.current = false;
    }
    toPlayer.current = false;
  }, [current?.id]);
  useLayoutEffect(() => {
    const viewport = channelViewport.current;
    const row = current && document.getElementById(`live-channel-${current.id}`);
    if (!row || !viewport?.contains(row) || viewport.scrollHeight <= viewport.clientHeight) return;
    const frame = viewport.getBoundingClientRect();
    const item = row.getBoundingClientRect();
    if (item.top < frame.top) viewport.scrollTop += item.top - frame.top;
    else if (item.bottom > frame.bottom) viewport.scrollTop += item.bottom - frame.bottom;
  }, [current?.id, presentation]);
  function tune(channel: Channel, focusPlayer: boolean, resumeFrom?: Source, playLine = false) {
    const target = resumeFrom ?? source;
    if (!target) return;
    const floating = presentation === "floating";
    if (floating) setPanel("collapsed");
    if (channel.id === current?.id) {
      if (focusPlayer) {
        const returnToPlayer = () => {
          heading.current?.focus({ preventScroll: true });
          scrollPage(0);
        };
        if (floating) requestAnimationFrame(returnToPlayer);
        else returnToPlayer();
      }
      return;
    }
    if (target.key !== source?.key) {
      setGroup("");
      setTerm("");
      setLimit(60);
    }
    returnToResume.current ||= !!resumeFrom;
    toPlayer.current = focusPlayer;
    continueOn.current =
      playLine || resumeFrom || (media.current && !media.current.paused) ? channel.favoriteKey : "";
    setParams(
      { source: target.key, channel: channel.favoriteKey },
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
      directory.current?.querySelectorAll<HTMLButtonElement>(".channel-pick") ?? [],
    );
    const index = buttons.indexOf(event.currentTarget);
    const next = buttons[index + (up ? -1 : 1)];
    if (next) {
      event.preventDefault();
      next.focus();
    }
  }
  function renderChannel(channel: Channel) {
    const saved = favorites.selected.has(channel.favoriteKey);
    const pending = favorites.saving.has(channel.favoriteKey);
    const chosen = current?.id === channel.id;
    return (
      <div className={chosen ? "channel-row chosen" : "channel-row"} key={channel.id}>
        <button
          type="button"
          id={`live-channel-${channel.id}`}
          aria-pressed={chosen}
          className="channel-pick"
          onClick={() => tune(channel, true)}
          onKeyDown={moveChannelFocus}
        >
          <ChannelMark channel={channel} />
          <span className="channel-text">
            <strong>{channel.name}</strong>
            {channel.group && <small>{groupName(channel.group)}</small>}
          </span>
          {chosen && <Check size={17} aria-hidden="true" />}
        </button>
        {favorites.status.data && (
          <button
            type="button"
            className="channel-favorite"
            aria-label={t(`收藏 ${channel.name}`, `Favorite ${channel.name}`)}
            aria-pressed={saved}
            aria-disabled={pending}
            onClick={(event) => {
              if (pending) return;
              const button = event.currentTarget;
              void favorites.change(channel.favoriteKey, !saved).then((changed) => {
                if (changed && (saved || chosen) && favoritesOnly &&
                    (document.activeElement === button || (!button.isConnected && document.activeElement === document.body)))
                  favoriteFilter.current?.focus();
              });
            }}
          >
            <Star size={18} aria-hidden="true" />
          </button>
        )}
      </div>
    );
  }
  if (favorites.accountChanged || resume.accountChanged)
    return (
      <Problem retry={() => window.location.reload()}>
        {t(
          "当前账号已切换，请刷新页面。",
          "The active account changed. Refresh the page.",
        )}
      </Problem>
    );
  const channelDirectory = (
    <section
      className="live-directory"
      ref={directory}
      id="live-channel-directory"
      tabIndex={-1}
      aria-labelledby="channel-heading"
    >
      <div className="channel-heading">
        <h2 id="channel-heading" className={presentation === "floating" ? "sr-only" : undefined}>{t("频道", "Channels")}</h2>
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
          {t("只看收藏", "Show favorites")}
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
      {pinnedChannel && (
        <section className="live-current-channel" aria-labelledby="live-current-channel-label">
          <h3 id="live-current-channel-label">{t("正在播放", "Now playing")}</h3>
          <div className="channels">{renderChannel(pinnedChannel)}</div>
        </section>
      )}
      <div className="channel-viewport" ref={channelViewport}>
        <div className="channels">{visibleChannels.map(renderChannel)}</div>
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
          <Empty figure="live"
            title={
              favoritesOnly &&
              !allLines?.some((channel) =>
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
        <More to="/live-sources">
          {t("管理直播源", "Manage sources")}
        </More>
        {source && (
          <>
            <label className="live-source-label" htmlFor="live-source-picker">
              {t("直播源", "Live source")}
            </label>
            <select
              className="live-source"
              id="live-source-picker"
              value={source.key}
              title={source.name}
              onChange={(e) => {
                setGroup("");
                setTerm("");
                setLimit(60);
                lastChannel.current = "";
                continueOn.current = "";
                returnToResume.current = false;
                setParams({ source: e.target.value });
              }}
            >
              {sources.data?.map((s) => (
                <option key={s.key} value={s.key}>
                  {s.name}
                </option>
              ))}
            </select>
          </>
        )}
      </header>
      {!current && resumeSource && resumeChannel && (
        <button
          ref={resumeButton}
          type="button"
          className="live-resume"
          onClick={() => tune(resumeChannel, true, resumeSource)}
        >
          <ChannelMark channel={resumeChannel} />
          <span className="channel-text">
            <small>{t("继续观看", "Continue watching")}</small>
            <strong>{resumeChannel.name}</strong>
            <small title={resumeSource.name}>{resumeSource.name}</small>
          </span>
          <span className="live-resume-play" aria-hidden="true"><Play size={17} fill="currentColor" /></span>
        </button>
      )}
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
        <Empty figure="live" title={t("直播源均已停用", "All live TV sources are off")} />
      ) : !source ? (
        <Empty figure="live"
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
        <div className={`live-layout${current ? " with-player" : ""}${presentation !== "docked" ? " live-channels-collapsed" : ""}`}>
          {current && (
            <section
              className="live-player"
              aria-labelledby="current-channel-title"
            >
              <header className="live-player-heading">
                <h1
                  id="current-channel-title"
                  ref={heading}
                  tabIndex={-1}
                  aria-live="polite"
                  aria-atomic="true"
                >
                  {current.name}
                </h1>
                <button
                  type="button"
                  className="secondary current-channel-favorite"
                  aria-pressed={favorites.selected.has(current.favoriteKey)}
                  disabled={!favorites.status.data}
                  aria-disabled={favorites.saving.has(current.favoriteKey)}
                  onClick={() => void favorites.change(current.favoriteKey, !favorites.selected.has(current.favoriteKey))}
                >
                  <Star size={16} aria-hidden="true" />
                  {t("收藏频道", "Favorite channel")}
                </button>
              </header>
              <PlayerStage title={t("直播播放", "Live playback")}>
                <Media
                  key={`${source.key}/${current.favoriteKey}`}
                  url={current.url}
                  relay={current.playback_url}
                  live
                  title={current.name}
                  autoplay={continueOn.current === current.favoriteKey}
                  onElement={setMedia}
                  onFailure={() => {
                    const next = lines[lineIndex + 1];
                    if (next) tune(next, false, undefined, true);
                  }}
                  onStarted={() => resume.remember({ source: source.key, channel: current.favoriteKey })}
                />
              </PlayerStage>
              <nav
                className="channel-controls"
                aria-label={t("切换频道", "Channel controls")}
              >
                <button type="button"
                  aria-haspopup={desktop && presentation !== "docked" ? "dialog" : undefined}
                  onClick={(event) => showDirectory(event.currentTarget)}>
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
              {lines.length > 1 && (
                <label className="live-line">
                  {t("播放线路", "Stream")}
                  <select value={current.favoriteKey} onChange={(event) => {
                    const line = lines.find((c) => c.favoriteKey === event.target.value);
                    if (line) tune(line, false, undefined, true);
                  }}>
                    {lines.map((line, i) => <option key={line.favoriteKey} value={line.favoriteKey}>
                      {i + 1} / {lines.length}
                    </option>)}
                  </select>
                  <small role="status">{lineIndex < lines.length - 1
                    ? t("播放失败时自动尝试下一条", "Tries the next stream on failure")
                    : t("已是最后一条线路", "Last stream")}</small>
                </label>
              )}
              <ProgrammeGuide
                key={`${source.key}-${current.id}`}
                source={source.key}
                guideId={current.tvgId || current.name}
              />
            </section>
          )}
          {current && desktop && (
            <div className="live-channel-divider">
              <button
                ref={panelToggle}
                className="live-panel-edge"
                type="button"
                aria-label={presentation === "docked" ? collapseLabel : expandLabel}
                title={presentation === "docked" ? collapseLabel : expandLabel}
                aria-controls="live-channel-directory"
                aria-expanded={presentation === "docked"}
                onClick={() => setPanel(presentation === "docked" ? "collapsed" : "docked")}
              >
                {presentation === "docked" ? <ChevronRight size={18} aria-hidden /> : <ChevronLeft size={18} aria-hidden />}
              </button>
            </div>
          )}
          {presentation === "docked" && channelDirectory}
          {presentation === "floating" && (
            <IdentityDialog
              title={t("频道", "Channels")}
              onDismiss={() => setPanel("collapsed")}
              className="live-channel-dialog"
              dismissOnBackdrop
              headerActions={
                <button type="button" className="icon-btn" aria-label={dockLabel} title={dockLabel}
                  onClick={() => {
                    focusDockedToggle.current = true;
                    setPanel("docked");
                  }}>
                  <PanelRightOpen size={18} aria-hidden />
                </button>
              }
            >
              {channelDirectory}
            </IdentityDialog>
          )}
        </div>
      )}
    </div>
  );
}
