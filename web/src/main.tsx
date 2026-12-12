import { I18nProvider } from "react-aria-components";
import {
  Component,
  lazy,
  Suspense,
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { usePluginEnabled, usePlugins } from "./plugins";
import { ChildProviderRouteSettings, ProviderRouteSettings } from "./providerRoutes";
import { createRoot } from "react-dom/client";
import {
  BrowserRouter,
  Link,
  matchPath,
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigate,
} from "react-router-dom";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowRight,
  Bookmark,
  Compass,
  History,
  HardDrive,
  LibraryBig,
  MonitorPlay,
} from "lucide-react";
import {
  api,
  client,
  message,
  post,
  query,
  type Session,
  type Site,
  useApi,
} from "./api";
import { Brand, Button, Problem, TextInput, Waiting } from "./ui";
import {
  useLang,
  useText,
} from "./preferences";
import { localizedSiteName } from "./messages";
import { useViewPreferences, ViewPreferencesProvider } from "./viewPreferences";
import { flush } from "./progress";
import { CustomCollection } from "./collections";
import { Browse, Personal, SearchView } from "./library";
import PersonCredits from "./PersonCredits";
import { QuickSearch } from "./QuickSearch";
import { AccountMenu, Preferences } from "./AccountMenu";
import { TabProgressContext, useTabProgress } from "./TabProgress";
import { kidsDestination } from "./kidsRoutes";
import type { KidsLoginStatus } from "./KidsLogin";
import { onExternalSessionChange, parentalLogin, readSession, sessionKey, signIn, signOut } from "./sessionScope";
import SiteLicenseGate from "./SiteLicenseGate";
import "animal-island-ui/style";
import "./style.css";
import "./settings.css";
import "./navigation.css";
import { DailyArtwork, Startup, useLoginArtwork, useRememberLoginArtwork } from "./DailyArtwork";
const Plugins = lazy(() => import("./PluginsPage"));
const ContentSource = lazy(() => import("./ContentSource"));
const HlsAdSettings = lazy(() => import("./HlsAdSettings"));
const ParentalControl = lazy(() => import("./ParentalControl"));
const KidsArea = lazy(() => import("./KidsArea"));
const KidsLogin = lazy(() => import("./KidsLogin"));
const KidsEntryNotice = lazy(() => import("./KidsLogin").then((module) => ({ default: module.KidsEntryNotice })));
const PlaybackSources = lazy(() => import("./PlaybackSources"));
const Profile = lazy(() => import("./Profile"));
const FederatedLogin = lazy(() => import("./FederatedLogin"));
const OwnerSetup = lazy(() => import("./FederatedLogin").then((module) => ({ default: module.OwnerSetup })));
const Player = lazy(() => import("./Player"));
const Live = lazy(() => import("./Live"));
const Admin = lazy(() => import("./Admin"));
const SiteLicenseNotice = lazy(() => import("./SiteLicenseNotice"));
const Discovery = lazy(() => import("./Discovery"));
const Rooms = lazy(() => import("./Rooms"));
const NasLibrary = lazy(() => import("./NasLibrary"));
const NasPlayback = lazy(() => import("./nas/Playback"));
const CloudLibrary = lazy(() => import("./CloudLibrary"));
const DownloadsPage = lazy(() => import("./DownloadsPage"));
const ResourceSearch = lazy(() => import("./ResourceSearch"));
const MagnetPlayer = lazy(() => import("./MagnetPlayer"));
const Integrations = lazy(() => import("./Integrations"));
function destination(pathname: string, search: string, hash: string) {
  const redirect = new URLSearchParams(search).get("redirect");
  const kidsLogin = pathname === "/kids" && redirect !== null;
  if (pathname !== "/login" && pathname !== "/register" && !kidsLogin)
    return pathname + search + hash;
  const fallback = kidsLogin ? "/kids" : "/";
  if (!redirect || !redirect.startsWith("/")) return fallback;
  try {
    const target = new URL(redirect, location.origin);
    if (
      target.origin === location.origin &&
      !["/login", "/register"].includes(target.pathname)
    )
      return target.pathname + target.search + target.hash;
  } catch {
    /* Malformed bookmarks return to the library. */
  }
  return fallback;
}
function Auth({ site, kidsEnabled }: { site: Site; kidsEnabled: boolean }) {
  const bing = useLoginArtwork();
  const t = useText(),
    loc = useLocation(),
    nav = useNavigate(),
    returnTo = destination(loc.pathname, loc.search, loc.hash),
    signup = loc.pathname === "/register" && site.AllowRegister !== false;
  const [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  async function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const form = Object.fromEntries(new FormData(e.currentTarget));
    setError("");
    setBusy(true);
    try {
      if (signup) {
        if (form.password !== form.confirmPassword)
          throw Error(t("两次输入的密码不一致", "Passwords do not match"));
        await post("/api/register", form);
      }
      await signIn("/api/login", {
        username: form.username,
        password: form.password,
      });
      if (["/login", "/register"].includes(loc.pathname))
        nav(returnTo, { replace: true });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="auth">
      <header>
        <Brand name={site.SiteName} />
        {kidsEnabled ? <div className="preferences">
          <Link className="text-action" to="/kids">{t("儿童登录", "Kids sign-in")}</Link><Preferences />
        </div> : <Preferences />}
      </header>
      <main className="auth-layout">
        <DailyArtwork bing={bing} />
        <div className="auth-form">
          {site.SetupPending ? <ScreenBoundary><Suspense fallback={<Waiting />}><OwnerSetup /></Suspense></ScreenBoundary> : <>
          <h1>
            {signup
              ? t("创建账号", "Create account")
              : kidsEnabled ? t("大人登录", "Grown-up sign-in") : t(
                  `登录${localizedSiteName(site.SiteName)}`,
                  `Sign in to ${localizedSiteName(site.SiteName)}`,
                )}
          </h1>
          <p>
            {t(
              "点播、直播与个人片库",
              "On demand, live TV and your personal library.",
            )}
          </p>
          <form onSubmit={submit} key={signup ? "register" : "login"}>
            <label>
              {t("用户名", "Username")}
              <TextInput
                name="username"
                autoComplete="username"
                required
                maxLength={signup ? 20 : 256}
              />
            </label>
            <label>
              {t("密码", "Password")}
              <TextInput
                type="password"
                name="password"
                autoComplete={signup ? "new-password" : "current-password"}
                minLength={signup ? 6 : undefined}
                required
              />
            </label>
            {signup && (
              <>
                <label>
                  {t("确认密码", "Confirm password")}
                  <TextInput
                    type="password"
                    name="confirmPassword"
                    required
                    autoComplete="new-password"
                  />
                </label>
                {(site.RequireInviteCode || site.requireInviteCode) && (
                  <label>
                    {t("邀请码", "Invitation code")}
                    <TextInput name="inviteCode" required />
                  </label>
                )}
              </>
            )}
            {error && <Problem>{error}</Problem>}
            <Button type="submit" disabled={busy} className="primary">
              {busy
                ? t("请稍候…", "Please wait…")
                : signup
                  ? t("注册并登录", "Create account")
                  : t("登录", "Sign in")}
              <ArrowRight size={17} />
            </Button>
          </form>
          {!signup && (
            <ScreenBoundary>
              <Suspense fallback={null}>
                <FederatedLogin />
              </Suspense>
            </ScreenBoundary>
          )}
          {site.AllowRegister !== false && (
            <Link
              className="text-action"
              to={query(signup ? "/login" : "/register", {
                redirect: returnTo === "/" ? undefined : returnTo,
                mode: signup && kidsEnabled ? "adult" : undefined,
                method: signup && kidsEnabled ? "local" : undefined,
              })}
              onClick={() => setError("")}
            >
              {signup
                ? t("已有账号？登录", "Already registered? Sign in")
                : t("创建账号", "Create an account")}
            </Link>
          )}
          </>}
        </div>
      </main>
    </div>
  );
}
function WatchTogetherRoute() {
  const enabled = usePluginEnabled("watch-together");
  const { list } = usePlugins();
  if (enabled === undefined)
    return list.isError ? (
      <Problem retry={list.refetch}>{message(list.error)}</Problem>
    ) : <Waiting />;
  return enabled ? <Rooms /> : <Navigate to="/" replace />;
}

function ViewPreferenceProblem() {
  const views = useViewPreferences();
  return views?.error != null ? <Problem retry={views.retry}>{message(views.error)}</Problem> : null;
}

function Shell({
  user,
  site,
  children,
}: {
  user: Session;
  site: Site;
  children: ReactNode;
}) {
  const t = useText(),
    nav = useNavigate(),
    loc = useLocation(),
    [err, setErr] = useState("");
  const progress = useTabProgress();
  useEffect(() => {
    const sync = () => {
      void flush(user.username, true);
    };
    sync();
    window.addEventListener("online", sync);
    return () => window.removeEventListener("online", sync);
  }, [user.username]);
  const nas = usePluginEnabled("nas-library");
  useRememberLoginArtwork(usePluginEnabled("bing-wallpaper"));
  const navGlint = useRef<HTMLSpanElement>(null);
  function glide(event: PointerEvent<HTMLElement>) {
    const glint = navGlint.current;
    if (!glint || event.pointerType !== "mouse" ||
        !matchMedia("(hover: hover) and (pointer: fine) and (prefers-reduced-motion: no-preference)").matches)
      return;
    const link = (event.target as Element).closest<HTMLAnchorElement>("a");
    if (!link || link.contains(event.relatedTarget as Node | null)) return;
    glint.style.transform = `translateX(${link.offsetLeft + link.offsetWidth / 2}px) translateX(-50%)`;
    glint.dataset.visible = "true";
  }
  const tabs = [
    ["/", t("片库", "Library"), LibraryBig],
    ...(nas ? [["/nas", t("本地片库", "Local library"), HardDrive] as const] : []),
    ["/discover", t("发现", "Discover"), Compass],
    ["/live", t("直播", "Live TV"), MonitorPlay],
    ["/favorites", t("收藏", "Favorites"), Bookmark],
    ["/history", t("历史", "History"), History],
  ] as const;
  const playingNas = loc.pathname === "/nas/play";
  const playingFilm = playingNas || matchPath("/play", loc.pathname) !== null;
  const currentTabPath = playingNas ? "/nas" : playingFilm ? "/" : loc.pathname;
  function tabLink(path: (typeof tabs)[number][0]) {
    return {
      ...progress.destination(path),
      "aria-current": matchPath(path, currentTabPath) ? "page" as const : undefined,
    };
  }
  async function logout() {
    try {
      await signOut();
      nav("/login?method=local", { replace: true, state: { signedOut: true } });
    } catch (e) {
      setErr(message(e));
    }
  }
  return (
    <ViewPreferencesProvider username={user.username} site={site.viewDefaults}>
      <div className="app-shell">
        <a className="skip" href="#content">
          {t("跳至内容", "Skip to content")}
        </a>
        <header className="top">
          <div className="nav-wrap">
            <Link
              {...progress.destination("/")}
              aria-label={t(
                `${localizedSiteName(site.SiteName)}首页`,
                `${localizedSiteName(site.SiteName)} home`,
              )}
            >
              <Brand name={site.SiteName} />
            </Link>
            <nav
              className="primary-nav"
              aria-label={t("主导航", "Main navigation")}
              onPointerOver={glide}
              onPointerLeave={() => navGlint.current?.removeAttribute("data-visible")}
            >
              <span ref={navGlint} className="primary-nav-glint" aria-hidden="true" />
              {tabs.map(([url, label, Icon]) => (
                <Link key={url} {...tabLink(url)}>
                  <Icon size={17} />
                  {label}
                </Link>
              ))}
            </nav>
            <div className="toolbar">
              <QuickSearch key={loc.key} />
              <AccountMenu user={user} logout={logout} error={err} />
            </div>
          </div>
        </header>
        <div className="workspace-scroll" tabIndex={0} role="region" aria-label={t("页面内容", "Page content")}>
          <main
            id="content"
            tabIndex={-1}
            className={
              playingFilm ? "workspace watch-page" : "workspace"
            }
            key={loc.pathname}
            ref={progress.main}
          >
            <ViewPreferenceProblem />
            {user.needsLocalPassword && <aside className="owner-recovery-notice" aria-label={t("站长密码提醒", "Owner password reminder")}>
              <AlertTriangle size={19} aria-hidden />
              <div>
                <strong>{t("尚未设置站长的本地密码", "The site owner has no local password")}</strong>
                <p>{t("设置本地密码，可在外部登录服务不可用时恢复访问。", "Set a local password to keep access if your sign-in provider is unavailable.")}</p>
              </div>
              <Link className="text-action" to="/play-stats?section=account&account=password">{t("设置本地密码", "Set local password")}</Link>
            </aside>}
            <TabProgressContext.Provider value={progress.visit}>{children}</TabProgressContext.Provider>
          </main>
        </div>
        <nav
          className="bottom-nav"
          aria-label={t("移动导航", "Mobile navigation")}
        >
          {tabs.map(([url, label, Icon]) => (
            <Link key={url} {...tabLink(url)}>
              <Icon size={20} />
              {label}
            </Link>
          ))}
        </nav>
      </div>
    </ViewPreferencesProvider>
  );
}
class ScreenBoundary extends Component<
  { children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? <LoadError /> : this.props.children;
  }
}
function LoadError() {
  const t = useText();
  return (
    <Problem retry={() => location.reload()}>
      {t(
        "页面加载失败，请检查网络后重试。",
        "This page could not load. Check your connection and retry.",
      )}
    </Problem>
  );
}

function KidsGate({ site, account, mode, retry, adultUrl }: {
  site: Site;
  account: "child" | "owner" | "adult" | "guest";
  mode: "closed" | "failed" | "adult";
  retry?: () => void;
  adultUrl: string;
}) {
  const t = useText();
  const navigate = useNavigate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function exit() {
    setBusy(true);
    setError("");
    try {
      await signOut();
      navigate(adultUrl, { replace: true });
    } catch (error) {
      setError(message(error));
      setBusy(false);
    }
  }
  const title = mode === "failed" ? t("暂时无法检查儿童模式", "Could not check kids mode")
    : mode === "adult" ? t("你已使用大人账号登录", "You’re signed in as a grown-up")
      : t("儿童模式已关闭", "Kids mode is off");
  const detail = mode === "failed" ? t("请检查连接后重试。", "Check your connection and try again.")
    : mode === "adult" ? t("你可以返回自己的片库继续观看。", "Return to your own library to keep watching.")
      : account === "owner" ? t("在「插件」里启用「家长控制」即可打开儿童模式。", "Turn on Parental controls in Plugins to open kids mode.")
        : t("请联系站长，在「插件」里启用「家长控制」。", "Ask the site owner to turn on Parental controls in Plugins.");
  return <Suspense fallback={<Startup />}><KidsEntryNotice site={site} title={title} detail={detail}
    retry={mode === "failed" ? retry : undefined} exit={account === "child" ? () => void exit() : undefined}
    busy={busy} error={error} action={<>
      {account === "owner" && mode === "closed" && <Link className="kids-quiet" to="/plugins">{t("前往插件管理", "Manage plugins")}</Link>}
      {(account === "adult" || account === "owner") && <Link className="kids-quiet" to="/">{t("返回我的片库", "Back to my library")}</Link>}
      {account === "guest" && <Link className="kids-quiet" to={adultUrl}>{t("大人登录", "Grown-up sign-in")}</Link>}
    </>} /></Suspense>;
}

function App() {
  const t = useText(),
    loc = useLocation();
  const site = useApi<Site>("/api/server-config"),
    lang = useLang();
  useEffect(() => {
    if (!site.data) return;
    const name = localizedSiteName(site.data.SiteName, lang);
    document.title = name;
    document
      .querySelectorAll(
        'meta[name="application-name"], meta[name="apple-mobile-web-app-title"]',
      )
      .forEach((meta) => meta.setAttribute("content", name));
  }, [lang, site.data]);
  const session = useQuery({
    queryKey: sessionKey,
    queryFn: ({ signal }) => readSession(signal),
    refetchOnWindowFocus: (query) => query.state.data?.role === "child" ? "always" : false,
  });
  const [checkingSession, setCheckingSession] = useState(false);
  const refreshSession = session.refetch;
  useEffect(() => {
    let generation = 0;
    const unlisten = onExternalSessionChange(() => {
      const current = ++generation;
      setCheckingSession(true);
      void client.cancelQueries({ queryKey: sessionKey, exact: true }).then(() => refreshSession()).finally(() => {
        if (current === generation) setCheckingSession(false);
      });
    });
    return () => { generation++; unlisten(); };
  }, [refreshSession]);
  const viewer = session.data;
  const child = viewer?.role === "child";
  const kidsRoute = /^\/kids(?:\/|$)/iu.test(loc.pathname);
  const kids = useQuery({
    queryKey: [parentalLogin],
    queryFn: ({ signal }) => api<KidsLoginStatus>(parentalLogin, { cache: "no-store", signal }),
    enabled: session.isSuccess && (!session.data || child || kidsRoute),
    staleTime: 0,
    retry: false,
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
    refetchInterval: child || kidsRoute ? 8_000 : false,
  });
  if (session.isPending || checkingSession) return <Startup />;
  if (session.isError)
    return (
      <Problem retry={() => session.refetch()}>
        {message(session.error)}
      </Problem>
    );
  const config = site.data ?? {};
  const status = kids.data;
  const returnTo = destination(loc.pathname, loc.search, loc.hash);
  const adultUrl = query("/login", {
    mode: "adult", method: "local",
    redirect: returnTo === "/" || /^\/kids(?:[/?#]|$)/iu.test(returnTo) ? undefined : returnTo,
  });
  if (child) {
    const target = kidsDestination(loc.pathname, loc.search, loc.hash);
    if (target !== loc.pathname + loc.search + loc.hash) return <Navigate to={target} state={loc.state} replace />;
    if (kids.isPending) return <Startup />;
    if (kids.isError || status?.enabled !== true) return <KidsGate site={config}
      mode={kids.isError ? "failed" : "closed"} retry={() => void kids.refetch()} account="child" adultUrl={adultUrl} />;
    return <ChildProviderRouteSettings key={viewer.username} username={viewer.username}>
      <ScreenBoundary><Suspense fallback={<Waiting />}>
        <KidsArea user={viewer} site={config} player={<Player />} />
      </Suspense></ScreenBoundary>
    </ChildProviderRouteSettings>;
  }
  if (kidsRoute && viewer) {
    if (kids.isPending) return <Startup />;
    return <KidsGate site={config} mode={kids.isError ? "failed" : status?.enabled ? "adult" : "closed"}
      account={viewer.role === "owner" ? "owner" : "adult"} retry={() => void kids.refetch()} adultUrl={adultUrl} />;
  }
  if (!session.data) {
    if (site.isPending) return <Startup />;
    if (site.data?.SetupPending) return <Auth site={site.data} kidsEnabled={false} />;
    const params = new URLSearchParams(loc.search);
    const needsAdult = loc.pathname === "/register" || (loc.pathname === "/login" && (
      params.get("mode") === "adult" || params.has("federation") || loc.hash.startsWith("#telegram=") ||
      (params.get("method") === "local" && !loc.state?.signedOut)
    ));
    if (kids.isPending && !needsAdult) return <Startup />;
    const kidsEnabled = !kids.isError && status?.enabled === true;
    if (kidsRoute && !kidsEnabled) return <KidsGate site={config} mode={kids.isError ? "failed" : "closed"}
      retry={() => void kids.refetch()} account="guest" adultUrl={adultUrl} />;
    if (kidsEnabled && !needsAdult) {
      if (!kidsRoute) return <Navigate to={query("/kids", { redirect: returnTo === "/" ? undefined : returnTo })} replace />;
      return <Suspense fallback={<Startup />}><KidsLogin site={config} profiles={status?.children ?? []} redirect={returnTo} adultUrl={adultUrl} /></Suspense>;
    }
    return <Auth site={config} kidsEnabled={kidsEnabled} key={needsAdult ? "adult" : "regular"} />;
  }
  return (
    <ProviderRouteSettings
      key={session.data.username}
      username={session.data.username}
      site={site.data?.providerRoutes}
    >
      {session.data.role === "owner" && <Suspense fallback={null}>
        <SiteLicenseNotice session={session.data} />
      </Suspense>}
      <Shell user={session.data} site={site.data || {}}>
        <ScreenBoundary>
          <Suspense fallback={<Waiting />}>
            <Routes>
              <Route
                path="/"
                element={
                  <Browse
                    site={site.data || {}}
                    admin={session.data.role === "owner"}
                  />
                }
              />
              <Route
                path="/source-browser"
                element={
                  <Browse
                    site={site.data || {}}
                    admin={session.data.role === "owner"}
                  />
                }
              />
              <Route
                path="/search"
                element={<SearchView site={site.data || {}} />}
              />
              <Route path="/play" element={<Player />} />
              <Route path="/plugins" element={<Plugins />} />
              <Route path="/content-source" element={<ContentSource />} />
              <Route path="/hls-ad-filter" element={<HlsAdSettings />} />
              <Route path="/parental-control" element={session.data.role === "owner" ? <ParentalControl /> : (
                <Problem>{t("仅站长可以管理家长控制。", "Only the site owner can manage parental controls.")}</Problem>
              )} />
              <Route
                path="/playback-sources"
                element={session.data.admin ? (
                  <Navigate to="/admin?section=sources" replace />
                ) : <PlaybackSources />}
              />
              <Route
                path="/live-sources"
                element={session.data.admin ? (
                  <Navigate to="/admin?section=live" replace />
                ) : <PlaybackSources kind="iptv" />}
              />
              <Route path="/downloads" element={<DownloadsPage />} />
              <Route path="/resources" element={<ResourceSearch />} />
              <Route path="/magnet" element={<MagnetPlayer />} />
              <Route
                path="/favorites"
                element={<Personal kind="favorites" />}
              />
              <Route
                path="/play-stats"
                element={<Profile user={session.data} />}
              />
              <Route
                path="/history"
                element={<Personal kind="playrecords" />}
              />
              <Route
                path="/live"
                element={<Live />}
              />
              <Route
                path="/douban"
                element={
                  <CustomCollection
                    site={site.data || {}}
                    loading={site.isPending}
                  />
                }
              />
              <Route path="/discover" element={<Discovery />} />
              <Route path="/person" element={<PersonCredits />} />
              <Route path="/watch-room" element={<WatchTogetherRoute />} />
              <Route path="/nas" element={<NasLibrary />} />
              <Route path="/nas/play" element={<NasPlayback />} />
              <Route path="/openlist" element={<CloudLibrary kind="openlist" />} />
              <Route path="/xiaoya" element={<CloudLibrary kind="xiaoya" />} />
              <Route path="/dropbox" element={<CloudLibrary kind="dropbox" />} />
              <Route path="/pan123" element={<CloudLibrary kind="pan123" />} />
              <Route path="/emby" element={<Integrations />} />
              <Route path="/tvbox" element={<Integrations />} />
              <Route
                path="/admin"
                element={
                  session.data.admin ? (
                    <Admin />
                  ) : (
                    <Problem>
                      {t("需要管理员权限", "Administrator access required")}
                    </Problem>
                  )
                }
              />
              {["/login", "/register"].map((path) => (
                <Route
                  key={path}
                  path={path}
                  element={
                    <Navigate
                      to={destination(loc.pathname, loc.search, loc.hash)}
                      replace
                    />
                  }
                />
              ))}
              <Route
                path="*"
                element={
                  <Problem>
                    {t("页面不存在", "Page not found")}{" "}
                    <Link to="/">{t("返回片库", "Back to library")}</Link>
                  </Problem>
                }
              />
            </Routes>
          </Suspense>
        </ScreenBoundary>
      </Shell>
    </ProviderRouteSettings>
  );
}
function LocalApp() {
  const lang = useLang();
  return (
    <I18nProvider locale={lang === "zh" ? "zh-CN" : "en-US"}>
      <SiteLicenseGate fallback={<Startup />}>
        <App />
      </SiteLicenseGate>
    </I18nProvider>
  );
}
if (!document.documentElement.hasAttribute("data-lune-offline"))
  createRoot(document.getElementById("root")!).render(
    <QueryClientProvider client={client}>
      <BrowserRouter useTransitions={false}>
        <LocalApp />
      </BrowserRouter>
    </QueryClientProvider>,
  );
