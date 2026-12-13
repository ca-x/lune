import { useEffect, useRef } from "react";
import { Link, useSearchParams } from "react-router-dom";
import "./profile.css";
import LocalRoutes from "./LocalRoutes";
import AccountSettings from "./AccountSettings";
import { ProfileAvatar, ProfileName } from "./ProfileIdentity";
import Tracking, {
  ContinueWatching,
  WatchHistory,
  useTracking,
} from "./Tracking";
import { message, useApi, type Session } from "./api";
import { Problem, Waiting } from "./ui";
import { ListSkeleton } from "./ListSkeleton";
import { useLang, useText } from "./preferences";
type Stats = {
  totalPlays: number;
  totalWatchTime: number;
  totalMovies: number;
  mostWatchedSource?: string;
};
function watchTime(seconds: number, lang: string) {
  const short = (amount: number, unit: "second" | "minute" | "hour") =>
    new Intl.NumberFormat(lang, {
      style: "unit",
      unit,
      unitDisplay: "short",
    }).format(amount);
  if (seconds > 0 && seconds < 60)
    return short(Math.max(1, Math.floor(seconds)), "second");
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return short(minutes, "minute");
  return [
    short(Math.floor(minutes / 60), "hour"),
    minutes % 60 ? short(minutes % 60, "minute") : "",
  ]
    .filter(Boolean)
    .join(" ");
}
export default function Profile({ user }: { user: Session }) {
  const [params] = useSearchParams();
  const selected = params.get("section");
  const navigation = useRef<HTMLElement>(null);
  useEffect(() => {
    const bar = navigation.current;
    const active = bar?.querySelector('[aria-current="page"]');
    if (!bar || !active || bar.scrollWidth <= bar.clientWidth) return;
    const link = active.getBoundingClientRect();
    const bounds = bar.getBoundingClientRect();
    bar.scrollLeft += link.left - bounds.left + (link.width - bounds.width) / 2;
  }, [selected]);
  const section =
    selected === "history" ||
    selected === "tracking" ||
    selected === "settings" ||
    selected === "account"
      ? selected
      : "overview";
  const inbox = useTracking();
  const unread = Object.values(inbox.data?.notifications ?? {}).filter(
    (n) => !n.read,
  ).length;
  const t = useText(),
    lang = useLang(),
    stats = useApi<Stats>("/api/user/my-stats", section === "overview");
  return (
    <div className="lune-profile">
      <header className="page-intro">
        <h1>{t("个人资料", "Profile")}</h1>
        <span className="profile-identity">
          <ProfileAvatar user={user} size={36} />
          <ProfileName user={user} />
        </span>
      </header>
      <nav
        ref={navigation}
        className="profile-nav"
        aria-label={t("个人资料栏目", "Profile sections")}
      >
        {(
          [
            ["overview", t("概览", "Overview")],
            ["account", t("账号设置", "Account settings")],
            ["history", t("观看记录", "Watch history")],
            ["tracking", t("追更与提醒", "Reminders")],
            ["settings", t("本地设置", "Local settings")],
          ] as const
        ).map(([id, label]) => (
          <Link
            key={id}
            to={`?section=${id}`}
            aria-current={section === id ? "page" : undefined}
          >
            {label}
            {id === "tracking" && unread > 0 && (
              <span aria-label={t(`${unread} 条未读`, `${unread} unread`)}>
                {unread}
              </span>
            )}
          </Link>
        ))}
      </nav>
      {section === "account" ? (
        <AccountSettings key={`${user.username}:${params.get("account") ?? ""}`} user={user} />
      ) : section === "settings" ? (
        <LocalRoutes />
      ) : section === "history" ? (
        <WatchHistory />
      ) : section === "tracking" ? (
        <Tracking />
      ) : (
        <>
          <ContinueWatching />
          <section className="track-panel">
            <h2>{t("观看统计", "Watch statistics")}</h2>
            {stats.isPending ? stats.isPaused ? (
              <Waiting>{t("当前离线，联网后将继续加载。", "Offline. Loading will resume when you reconnect.")}</Waiting>
            ) : (
              <ListSkeleton variant="cards" className="profile-stats" />
            ) : !stats.data ? (
              <Problem retry={() => stats.refetch()}>
                {message(stats.error)}
              </Problem>
            ) : (
              <dl className="profile-stats">
                {[
                  [
                    t("观看时长", "Watch time"),
                    watchTime(stats.data.totalWatchTime, lang),
                  ],
                  [t("播放次数", "Plays"), stats.data.totalPlays],
                  [t("已看影片", "Titles watched"), stats.data.totalMovies],
                ].map(([label, value]) => (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>
                      {typeof value === "number"
                        ? value.toLocaleString(lang)
                        : value}
                    </dd>
                  </div>
                ))}
              </dl>
            )}
            {stats.isRefetchError && (
              <Problem retry={stats.refetch}>
                {t("统计暂未更新。", "Statistics could not be refreshed.")}
              </Problem>
            )}
          </section>
        </>
      )}
    </div>
  );
}
