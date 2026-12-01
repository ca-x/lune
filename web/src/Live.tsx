import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import {
  ArrowLeft,
  CalendarDays,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ListVideo,
  Radio,
  Search,
} from "lucide-react";
import { usePluginSources } from "./plugins";
import { query, useApi, message, safeMedia } from "./api";
import { Button, Empty, More, Problem, Waiting } from "./ui";
import { useLang, useText } from "./preferences";
import Media from "./media";
import "./live.css";
type Channel = {
  id: string;
  tvgId: string;
  name: string;
  group: string;
  url: string;
  playback_url?: string;
  logo: string;
};
type Programme = { title: string; start: string; end: string };

function xmltvTime(raw: string) {
  const match =
    /^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})?(?:\s+([+-]\d{2})(\d{2})|\s+UTC)?$/i.exec(
      raw.trim(),
    );
  if (!match) return;
  const [
    ,
    year,
    month,
    day,
    hour,
    minute,
    second = "00",
    offset,
    offsetMinutes,
  ] = match;
  const iso = `${year}-${month}-${day}T${hour}:${minute}:${second}${offset ? `${offset}:${offsetMinutes}` : "Z"}`;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? new Date(ms) : undefined;
}

function ProgrammeGuide({
  channel,
  source,
}: {
  channel: Channel;
  source: string;
}) {
  const t = useText(),
    lang = useLang();
  const [open, setOpen] = useState(false),
    [limit, setLimit] = useState(30);
  const epg = useApi<{ data: { programs: Programme[] } }>(
    query("/api/live/epg", { source, tvgId: channel.tvgId || channel.name }),
    open,
  );
  const programs = epg.data?.data.programs ?? [];
  const date = new Intl.DateTimeFormat(lang, {
    month: "short",
    day: "numeric",
  });
  const time = new Intl.DateTimeFormat(lang, {
    hour: "2-digit",
    minute: "2-digit",
  });
  return (
    <details
      className="programme-guide"
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary>
        <CalendarDays size={18} aria-hidden="true" />
        {t("节目单", "Programme guide")}
        <ChevronDown size={17} aria-hidden="true" />
      </summary>
      {open &&
        (epg.isPending ? (
          <Waiting />
        ) : epg.isError ? (
          <Problem retry={() => epg.refetch()}>
            {t("节目单暂时无法读取。", "The programme guide is unavailable.")}
          </Problem>
        ) : programs.length ? (
          <>
            <ol>
              {programs.slice(0, limit).map((p, i) => {
                const start = xmltvTime(p.start),
                  end = xmltvTime(p.end);
                return (
                  <li key={`${p.start}-${i}`}>
                    <span className="programme-time">
                      {start ? (
                        <time dateTime={start.toISOString()}>
                          {date.format(start)} · {time.format(start)}
                        </time>
                      ) : (
                        p.start
                      )}{" "}
                      –{" "}
                      {end ? (
                        <time dateTime={end.toISOString()}>
                          {start &&
                            date.format(start) !== date.format(end) &&
                            `${date.format(end)} · `}
                          {time.format(end)}
                        </time>
                      ) : (
                        p.end
                      )}
                    </span>
                    <span>{p.title}</span>
                  </li>
                );
              })}
            </ol>
            {limit < programs.length && (
              <Button
                className="secondary"
                onPress={() => setLimit((n) => n + 30)}
              >
                {t("更多节目", "More programmes")}
              </Button>
            )}
          </>
        ) : (
          <p>
            {t(
              "暂无此频道的节目单。",
              "No programme guide is available for this channel.",
            )}
          </p>
        ))}
    </details>
  );
}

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

export default function Live({ admin }: { admin: boolean }) {
  const t = useText(),
    nav = useNavigate(),
    location = useLocation();
  const [params, setParams] = useSearchParams(),
    [term, setTerm] = useState(""),
    [group, setGroup] = useState(""),
    [limit, setLimit] = useState(60);
  const directory = useRef<HTMLElement>(null),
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
      </header>
      {sources.isPending ? (
        <Waiting />
      ) : sources.isError ? (
        <Problem retry={() => sources.refetch()}>
          {message(sources.error)}
        </Problem>
      ) : !source && sources.available ? (
        <Empty title={t("直播源均已停用", "All live TV sources are off")} action={<More to="/plugins">{t("管理插件", "Manage plugins")}</More>} />
      ) : !source ? (
        <Empty
          title={t("暂无直播源", "No live sources")}
          hint={t(
            "添加直播订阅后，可在这里收看频道。",
            "Add a live subscription to watch channels here.",
          )}
          action={
            admin && (
              <More to="/admin">
                {t("管理直播源", "Configure live sources")}
              </More>
            )
          }
        />
      ) : listing.isPending ? (
        <Waiting />
      ) : listing.isError ? (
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
                channel={current}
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
            <div className="channel-viewport">
              <div className="channels">
                {matches.slice(0, limit).map((c) => (
                  <button
                    type="button"
                    id={`live-channel-${c.id}`}
                    aria-pressed={current?.id === c.id}
                    className={current?.id === c.id ? "chosen" : ""}
                    key={c.id}
                    onClick={() => tune(c, true)}
                  >
                    <ChannelMark channel={c} />
                    <span className="channel-text">
                      <strong>{c.name}</strong>
                      {c.group && <small>{groupName(c.group)}</small>}
                    </span>
                    {current?.id === c.id && (
                      <Check size={17} aria-hidden="true" />
                    )}
                  </button>
                ))}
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
                    channels.length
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
