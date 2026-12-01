import { useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import "./profile.css";
import { CircleUserRound } from "lucide-react";
import Tracking, {
  ContinueWatching,
  WatchHistory,
  useTracking,
} from "./Tracking";
import { message, post, useApi, type Session } from "./api";
import { Button, Problem, TextInput, Waiting } from "./ui";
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
  const section =
    selected === "history" || selected === "tracking" ? selected : "overview";
  const inbox = useTracking();
  const unread = Object.values(inbox.data?.notifications ?? {}).filter(
    (n) => !n.read,
  ).length;
  const t = useText(),
    lang = useLang(),
    stats = useApi<Stats>("/api/user/my-stats", section === "overview"),
    [error, setError] = useState<Error | null>(null),
    [done, setDone] = useState(false),
    [busy, setBusy] = useState(false);
  return (
    <div className="lune-profile">
      <header className="page-intro">
        <h1>{t("个人资料", "Profile")}</h1>
        <span className="profile-identity">
          <CircleUserRound size={18} aria-hidden />
          {user.username}
        </span>
      </header>
      <nav
        className="profile-nav"
        aria-label={t("个人资料栏目", "Profile sections")}
      >
        {(
          [
            ["overview", t("概览", "Overview")],
            ["history", t("观看记录", "Watch history")],
            ["tracking", t("追更与提醒", "Reminders")],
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
      {section === "history" ? (
        <WatchHistory />
      ) : section === "tracking" ? (
        <Tracking />
      ) : (
        <>
          <ContinueWatching />
          <section className="track-panel">
            <h2>{t("观看统计", "Watch statistics")}</h2>
            {stats.isPending ? (
              <Waiting>
                {stats.isPaused
                  ? t(
                      "当前离线，联网后将继续加载。",
                      "Offline. Loading will resume when you reconnect.",
                    )
                  : undefined}
              </Waiting>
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
          {user.role !== "owner" && (
            <section className="track-panel profile-account">
              <h2>{t("修改密码", "Change password")}</h2>
              <form
                className="inline-form"
                onSubmit={async (e) => {
                  e.preventDefault();
                  const form = e.currentTarget;
                  setBusy(true);
                  setError(null);
                  setDone(false);
                  try {
                    await post(
                      "/api/change-password",
                      Object.fromEntries(new FormData(form)),
                    );
                    form.reset();
                    setDone(true);
                  } catch (err) {
                    setError(
                      err instanceof Error ? err : new Error(message(err)),
                    );
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                <label>
                  {t("新密码", "New password")}
                  <TextInput
                    type="password"
                    name="newPassword"
                    enterKeyHint="done"
                    minLength={6}
                    required
                    autoComplete="new-password"
                  />
                </label>
                <Button type="submit" className="secondary" disabled={busy}>
                  {busy
                    ? t("正在保存…", "Saving…")
                    : t("保存密码", "Update password")}
                </Button>
              </form>
              {done && (
                <p role="status">
                  {t("密码已更新。", "Password updated.")}{" "}
                  <a className="text-action" href="/play-stats">
                    {t("重新登录", "Sign in again")}
                  </a>
                </p>
              )}
              {error && <Problem>{message(error)}</Problem>}
            </section>
          )}
        </>
      )}
    </div>
  );
}
