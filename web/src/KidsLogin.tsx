import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Avatar, Button, Card, Form, Input, NoData } from "animal-island-ui";
import { ArrowLeftIcon, ArrowRightIcon, BearIcon, CatIcon, ChevronRightIcon, LockIcon, MoonStarIcon, OwlIcon, RabbitIcon, UserIcon } from "naive-icons";
import { Link, useNavigate } from "react-router-dom";
import { ApiError, message, type Site } from "./api";
import { kidsDestination } from "./kidsRoutes";
import KidsScene from "./KidsScene";
import { KidsBrand, KidsFeedback } from "./KidsUI";
import { useText } from "./preferences";
import { parentalLogin, signIn } from "./sessionScope";
import "./kids.css";

export type KidsProfile = { id: string; displayName: string };
export type KidsLoginStatus = { enabled: boolean; children: KidsProfile[] };

const animals = [RabbitIcon, BearIcon, CatIcon, OwlIcon];

export function KidsEntryNotice({ site, title, detail, action, retry, exit, busy, error, interactive = false }: {
  site: Site;
  title: string;
  detail: string;
  action: ReactNode;
  retry?: () => void;
  exit?: () => void;
  busy: boolean;
  error: string;
  interactive?: boolean;
}) {
  const t = useText();
  return <div className="kids-space kids-login">
    <header className="kids-top kids-frame"><KidsBrand name={site.SiteName} /></header>
    <main className="kids-frame kids-login-main">
      <Card className="kids-login-panel">
        <MoonStarIcon className="kids-notice-moon" size={38} aria-hidden />
        <h1 aria-live="polite">{title}</h1>
        <p>{detail}</p>
        <div className="kids-notice-actions">
          {retry && <Button type="primary" size="large" onClick={retry}>{t("重试", "Retry")}</Button>}
          {exit && <Button size="large" disabled={busy} onClick={exit}>
            {busy ? t("正在退出…", "Signing out…") : t("退出后大人登录", "Sign out for grown-up access")}
          </Button>}
          {action}
        </div>
        {error && <KidsFeedback>{error}</KidsFeedback>}
      </Card>
      <KidsScene interactive={interactive} />
    </main>
  </div>;
}

export default function KidsLogin({ site, profiles, redirect, adultUrl }: {
  site: Site;
  profiles: KidsProfile[];
  redirect: string;
  adultUrl: string;
}) {
  const t = useText();
  const navigate = useNavigate();
  const [selected, choose] = useState<string>();
  const profile = profiles.find(({ id }) => id === selected);
  const ProfileAnimal = animals[profile ? profiles.indexOf(profile) % animals.length : 0];
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const form = useRef<HTMLFormElement>(null);
  const submitting = useRef(false);
  const lastChoice = useRef<string>(undefined);
  useLayoutEffect(() => {
    if (!profile && lastChoice.current) {
      document.getElementById(`kids-profile-${lastChoice.current}`)?.focus();
      lastChoice.current = undefined;
    }
  }, [profile]);

  async function submit() {
    if (!profile || !form.current || submitting.current) return;
    const data = new FormData(form.current);
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await signIn(parentalLogin, { profileId: profile.id, password: String(data.get("password") || "") });
      const location = new URL(redirect, window.location.origin);
      navigate(kidsDestination(location.pathname, location.search, location.hash), { replace: true, state: { kidsWelcome: true } });
    } catch (error) {
      setError(error instanceof ApiError && error.status === 401
        ? t("密码不对，再试一次吧。", "That password didn’t match. Try again.")
        : error instanceof ApiError && error.status === 403 && error.message === "今天的观看时间用完了"
          ? t("今天的观看时间用完啦，明天再来吧！", "That’s all for today. Come back tomorrow!") : message(error));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }

  return (
    <div className="kids-space kids-login">
      <header className="kids-top kids-frame">
        <KidsBrand name={site.SiteName} />
        <Link className="kids-quiet" to={adultUrl}><UserIcon size={20} aria-hidden />{t("大人登录", "Grown-up sign-in")}</Link>
      </header>
      <main className="kids-frame kids-login-main">
        <Card className="kids-login-panel">
          <h1>{t("儿童登录", "Kids sign-in")}</h1>
          {profile ? (
            <>
              <div className="kids-current-profile">
                <div><Avatar size={42} icon={<ProfileAnimal size={27} />} aria-hidden /><strong dir="auto">{profile.displayName}</strong></div>
                <Button type="text" size="large" disabled={busy} icon={<ArrowLeftIcon size={18} aria-hidden />}
                  onClick={() => { lastChoice.current = profile.id; choose(undefined); setError(""); }}>
                  {t("换个人", "Switch profile")}
                </Button>
              </div>
              <Form ref={form} layout="vertical" colon={false} onFinish={submit} method="post" action={parentalLogin} key={profile.id}>
                <Form.Item name="kids-login-secret" label={t("密码", "Password")} className="kids-login-field">
                  <Input className="kids-input" size="large" name="password" type="password" autoComplete="current-password"
                    prefix={<LockIcon size={22} aria-hidden />} required autoFocus enterKeyHint="go" readOnly={busy}
                    aria-invalid={!!error} aria-describedby={error ? "kids-login-error" : undefined}
                    onChange={() => { if (error) setError(""); }} />
                </Form.Item>
                {error && <KidsFeedback id="kids-login-error">{error}</KidsFeedback>}
                <Button className="kids-sign-in" type="primary" size="large" htmlType="submit" disabled={busy} block>
                  <span className="kids-button-label">{busy ? t("正在登录…", "Signing in…") : t("进入片库", "Go to the library")}<ArrowRightIcon size={20} aria-hidden /></span>
                </Button>
              </Form>
            </>
          ) : profiles.length ? (
            <>
              <p>{t("选一选，今天是谁来看？", "Who’s watching today?")}</p>
              <ul className="kids-profile-list" role="list">
                {profiles.map(({ id, displayName }, index) => {
                  const Animal = animals[index % animals.length];
                  return <li key={id}>
                    <Button id={`kids-profile-${id}`} className="kids-profile-choice" size="large" block
                      onClick={() => { choose(id); setError(""); }}>
                      <span className="kids-profile-label">
                        <Avatar size={42} icon={<Animal size={27} />} aria-hidden />
                        <span dir="auto">{displayName}</span>
                        <ChevronRightIcon size={20} aria-hidden />
                      </span>
                    </Button>
                  </li>;
                })}
              </ul>
            </>
          ) : (
            <NoData variant="simple" size="small" title={t("还没有儿童账号", "No profiles yet")}
              description={t("请让家长从右上角登录并添加账号。", "Ask a grown-up to sign in above and add one.")} />
          )}
        </Card>
        <KidsScene interactive />
      </main>
    </div>
  );
}
