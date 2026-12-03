import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { CalendarDays, ChevronDown } from "lucide-react";
import { api, query } from "./api";
import { useLang, useText } from "./preferences";
import { Button, Problem } from "./ui";
import { ListSkeleton } from "./ListSkeleton";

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

export default function ProgrammeGuide({
  guideId,
  source,
}: {
  guideId: string;
  source: string;
}) {
  const t = useText(),
    lang = useLang();
  const [limit, setLimit] = useState(30);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timeout = window.setInterval(() => setNow(Date.now()), 15_000);
    function syncClock() {
      if (!document.hidden) setNow(Date.now());
    }
    document.addEventListener("visibilitychange", syncClock);
    return () => {
      clearInterval(timeout);
      document.removeEventListener("visibilitychange", syncClock);
    };
  }, []);
  const endpoint = query("/api/live/epg", { source, tvgId: guideId });
  const epg = useQuery({
    queryKey: [endpoint],
    queryFn: ({ signal }) =>
      api<{ data: { programs: Programme[] } }>(endpoint, { signal }),
    refetchInterval: 15 * 60_000,
  });
  const programs = useMemo(
    () =>
      (epg.data?.data.programs ?? [])
        .map((programme) => ({
          programme,
          start: xmltvTime(programme.start),
          end: xmltvTime(programme.end),
        }))
        .sort(
          (a, b) =>
            (a.start?.getTime() ?? Infinity) - (b.start?.getTime() ?? Infinity),
        ),
    [epg.data],
  );
  const current = programs.reduce<(typeof programs)[number] | undefined>(
    (playing, item) =>
      item.start &&
      item.end &&
      item.start.getTime() <= now &&
      now < item.end.getTime()
        ? item
        : playing,
    undefined,
  );
  const next = programs.find(({ start }) => start && start.getTime() > now);
  const date = new Intl.DateTimeFormat(lang, {
    month: "short",
    day: "numeric",
  });
  const time = new Intl.DateTimeFormat(lang, {
    hour: "2-digit",
    minute: "2-digit",
  });
  return (
    <section aria-label={t("电视节目", "TV programming")}>
      {epg.isPending ? (
        <ListSkeleton variant="cards" className="programme-highlights" count={2}
          label={t("正在读取节目单…", "Loading programme guide…")} />
      ) : epg.isError && !epg.data ? (
        <Problem retry={() => void epg.refetch()}>
          {t("节目单暂时无法读取。", "The programme guide is unavailable.")}
        </Problem>
      ) : current || next ? (
        <dl className="programme-highlights">
          {current?.start && current.end && (
            <div>
              <dt>{t("正在播", "On now")}</dt>
              <dd>
                <strong>{current.programme.title}</strong>
                <span className="programme-time">
                  <time dateTime={current.start.toISOString()}>
                    {time.format(current.start)}
                  </time>
                  {" – "}
                  <time dateTime={current.end.toISOString()}>
                    {time.format(current.end)}
                  </time>
                </span>
                <progress
                  aria-label={t("当前节目进度", "Current programme progress")}
                  value={now - current.start.getTime()}
                  max={current.end.getTime() - current.start.getTime()}
                />
              </dd>
            </div>
          )}
          {next?.start && (
            <div>
              <dt>{t("接下来", "Up next")}</dt>
              <dd>
                <strong>{next.programme.title}</strong>
                <time
                  className="programme-time"
                  dateTime={next.start.toISOString()}
                >
                  {date.format(next.start)} · {time.format(next.start)}
                </time>
              </dd>
            </div>
          )}
        </dl>
      ) : (
        <p className="programme-status">
          {programs.length
            ? t(
                "当前时段暂无节目。",
                "No programming is listed for the current time.",
              )
            : t(
                "暂无此频道的节目单。",
                "No programme guide is available for this channel.",
              )}
        </p>
      )}
      {programs.length > 0 && (
        <details className="programme-guide">
          <summary>
            <CalendarDays size={18} aria-hidden="true" />
            {t("完整节目单", "Full programme guide")}
            <ChevronDown size={17} aria-hidden="true" />
          </summary>
          <ol>
            {programs.slice(0, limit).map(({ programme: p, start, end }, i) => (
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
            ))}
          </ol>
          {limit < programs.length && (
            <Button
              className="secondary"
              onPress={() => setLimit((n) => n + 30)}
            >
              {t("更多节目", "More programmes")}
            </Button>
          )}
        </details>
      )}
    </section>
  );
}
