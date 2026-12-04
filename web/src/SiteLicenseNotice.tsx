import { useEffect, useId, useState, type FormEvent } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import type { Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import { useLang, useText } from "./preferences";
import { licenseSettingsPath, maxReminderDays, maxTimeout, secondsPerDay, useSiteLicense } from "./SiteLicense";
import { Button } from "./ui";

const snoozeKey = "lune.license.snooze";
type Snooze = { license: string; until: number };
type Choice = "none" | "today" | "days";

function readSnooze(): Snooze | undefined {
  try {
    const value = JSON.parse(localStorage.getItem(snoozeKey) ?? "null");
    if (typeof value?.license === "string" && Number.isSafeInteger(value.until)) return value;
  } catch {
    // The dialog still works if storage is unavailable in this browser.
  }
}

export default function SiteLicenseNotice({ session }: { session: Session }) {
  const view = useSiteLicense(session);
  const license = view.data;
  const location = useLocation();
  const navigate = useNavigate();
  const [snoozed, setSnoozed] = useState(readSnooze);
  const [dismissed, setDismissed] = useState<string>();
  const [clock, setClock] = useState(Date.now);

  const eligible = !view.isError && license?.canInstall && license.licenseId && license.expiresAt &&
    (license.licensedEdition === "professional" || license.licensedEdition === "ultimate");
  const expiry = eligible ? license.expiresAt : null;
  const key = expiry === null ? undefined : `${license?.licenseId}:${expiry}`;
  const until = key && snoozed?.license === key ? snoozed.until : 0;
  useEffect(() => {
    const remaining = until - Date.now();
    if (remaining <= 0) return;
    const wake = window.setTimeout(() => setClock(Date.now()), Math.min(remaining, maxTimeout));
    return () => window.clearTimeout(wake);
  }, [until, clock]);

  if (!license || !key || expiry === null || until > Math.max(clock, Date.now())) return null;
  const expired = license.status === "expired";
  const soon = license.status === "active" && license.reminderDays > 0 &&
    expiry - license.serverTime <= license.reminderDays * secondsPerDay;
  if (!expired && !soon) return null;
  if (location.pathname === "/admin" && new URLSearchParams(location.search).get("license") === "settings") return null;

  const notice = `${key}:${license.status}`;
  if (dismissed === notice) return null;

  function dismiss() {
    setDismissed(notice);
  }

  return <ExpiryDialog
    key={notice}
    expired={expired}
    expiry={expiry}
    onDismiss={dismiss}
    onSnooze={(until) => {
      const value = { license: key, until };
      setClock(Date.now());
      setSnoozed(value);
      try {
        localStorage.setItem(snoozeKey, JSON.stringify(value));
      } catch {
        // Keep the current tab snoozed even when storage is unavailable.
      }
    }}
    onRenew={() => {
      dismiss();
      void navigate(licenseSettingsPath);
    }}
  />;
}

function ExpiryDialog({ expired, expiry, onDismiss, onSnooze, onRenew }: {
  expired: boolean;
  expiry: number;
  onDismiss: () => void;
  onSnooze: (until: number) => void;
  onRenew: () => void;
}) {
  const t = useText();
  const lang = useLang();
  const daysId = useId();
  const [choice, setChoice] = useState<Choice>("none");
  const [days, setDays] = useState("7");
  const date = new Date(expiry * 1_000);
  const when = Number.isFinite(date.getTime()) ? date.toLocaleString(lang === "zh" ? "zh-CN" : "en", {
    year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  }) : "";

  function acknowledge(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (choice === "none") return onDismiss();
    const now = new Date();
    if (choice === "today") {
      now.setHours(24, 0, 0, 0);
      onSnooze(now.getTime());
    } else {
      now.setDate(now.getDate() + Number(days));
      onSnooze(now.getTime());
    }
  }

  return <IdentityDialog
    title={expired ? t("授权已过期", "License expired") : t("授权即将到期", "License expires soon")}
    onDismiss={onDismiss}
    className="site-license-notice"
  >
    <p>{expired
      ? t("站点正在使用自托管版。导入新授权可恢复付费版本。", "The site is running in Selfhost edition. Import a new license to restore the paid edition.")
      : t(`当前授权将在 ${when} 到期。`, `The current license expires on ${when}.`)}</p>
    <form onSubmit={acknowledge}>
      <fieldset className="license-snooze">
        <legend>{t("暂停提醒", "Pause reminders")}</legend>
        {([
          ["none", t("仅关闭本次", "Dismiss this time")],
          ["today", t("今天不再提醒", "Until tomorrow")],
          ["days", t("自定义天数", "For a set number of days")],
        ] as const).map(([value, label]) => <label key={value} className="license-snooze-option">
          <input type="radio" name="snooze" value={value} checked={choice === value} onChange={() => setChoice(value)} />
          {label}
        </label>)}
        {choice === "days" && <div className="license-snooze-days">
          <label htmlFor={daysId}>{t("暂停天数", "Days to pause")}</label>
          <input id={daysId} type="number" inputMode="numeric" min={1} max={maxReminderDays} step={1}
            required value={days} onChange={(event) => setDays(event.currentTarget.value)} />
        </div>}
      </fieldset>
      <footer>
        <Button className="secondary" type="submit">{t("知道了", "Got it")}</Button>
        <Button className="primary" type="button" onPress={onRenew}>{t("前往续期", "Renew license")}</Button>
      </footer>
    </form>
  </IdentityDialog>;
}
