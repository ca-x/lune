import { I18nProvider } from "react-aria-components";
import {
  Component,
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type FormEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { usePluginEnabled, usePlugins } from "./plugins";
import { ProviderRouteSettings } from "./providerRoutes";
import { createRoot } from "react-dom/client";
import {
  BrowserRouter,
  Link,
  NavLink,
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigationType,
  useNavigate,
} from "react-router-dom";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import {
  ArrowRight,
  Bookmark,
  Compass,
  History,
  HardDrive,
  LibraryBig,
  MonitorPlay,
  Search as SearchIcon,
} from "lucide-react";
import {
  api,
  ApiError,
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
import { flush } from "./progress";
import { CustomCollection } from "./collections";
import { Browse, Personal, SearchView } from "./library";
import { AccountMenu, Preferences } from "./AccountMenu";
import "./style.css";
import "./settings.css";
import "./navigation.css";
import { DailyArtwork, Startup, useLoginArtwork, useRememberLoginArtwork } from "./DailyArtwork";
import { clearVideoTasks } from "./player-tools/videoDownloadTasks";
const Plugins = lazy(() => import("./PluginsPage"));
const PlaybackSources = lazy(() => import("./PlaybackSources"));
const Profile = lazy(() => import("./Profile"));
const FederatedLogin = lazy(() => import("./FederatedLogin"));
const Player = lazy(() => import("./Player"));
const Live = lazy(() => import("./Live"));
const Admin = lazy(() => import("./Admin"));
const Discovery = lazy(() => import("./Discovery"));
const Rooms = lazy(() => import("./Rooms"));
const NasLibrary = lazy(() => import("./NasLibrary"));
const CloudLibrary = lazy(() => import("./CloudLibrary"));
const DownloadsPage = lazy(() => import("./DownloadsPage"));
const ResourceSearch = lazy(() => import("./ResourceSearch"));
const MagnetPlayer = lazy(() => import("./MagnetPlayer"));
const Integrations = lazy(() => import("./Integrations"));
function destination(pathname: string, search: string, hash: string) {
  if (pathname !== "/login" && pathname !== "/register")
    return pathname + search + hash;
  const redirect = new URLSearchParams(search).get("redirect");
  if (!redirect || !redirect.startsWith("/")) return "/";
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
  return "/";
}
function Auth({ site }: { site: Site }) {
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
      await post("/api/login", {
        username: form.username,
        password: form.password,
      });
      const user = await api<Session>("/api/session");
      client.setQueryData(["/api/session"], user);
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
        <Preferences />
      </header>
      <main className="auth-layout">
        <DailyArtwork bing={bing} />
        <div className="auth-form">
          <h1>
            {signup
              ? t("创建账号", "Create account")
              : t(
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
              })}
              onClick={() => setError("")}
            >
              {signup
                ? t("已有账号？登录", "Already registered? Sign in")
                : t("创建账号", "Create an account")}
            </Link>
          )}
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
  const navigation = useNavigationType(),
    previousPath = useRef(loc.pathname);
  useLayoutEffect(() => {
    if (loc.pathname !== previousPath.current && navigation !== "POP")
      window.scrollTo({ top: 0, behavior: "instant" });
    previousPath.current = loc.pathname;
  }, [loc.pathname, navigation]);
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
    ...(nas ? [["/nas", "NAS", HardDrive] as const] : []),
    ["/discover", t("发现", "Discover"), Compass],
    ["/live", t("直播", "Live TV"), MonitorPlay],
    ["/favorites", t("收藏", "Favorites"), Bookmark],
    ["/history", t("历史", "History"), History],
  ] as const;
  async function logout() {
    try {
      await post("/api/logout", {});
      client.clear();
      client.setQueryData(["/api/session"], null);
      nav("/login?method=local", { replace: true });
    } catch (e) {
      setErr(message(e));
    }
  }
  return (
    <>
      <a className="skip" href="#content">
        {t("跳至内容", "Skip to content")}
      </a>
      <header className="top">
        <div className="nav-wrap">
          <Link
            to="/"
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
              <NavLink key={url} to={url} end>
                <Icon size={17} />
                {label}
              </NavLink>
            ))}
          </nav>
          <div className="toolbar">
            <NavLink
              className="icon-btn"
              to="/search"
              aria-label={t("搜索", "Search")}
            >
              <SearchIcon size={20} aria-hidden />
            </NavLink>
            <AccountMenu user={user} logout={logout} error={err} />
          </div>
        </div>
      </header>
      <main
        id="content"
        tabIndex={-1}
        className={
          loc.pathname === "/play" ? "workspace watch-page" : "workspace"
        }
        key={loc.pathname}
      >
        {children}
      </main>
      <nav
        className="bottom-nav"
        aria-label={t("移动导航", "Mobile navigation")}
      >
        {tabs.map(([url, label, Icon]) => (
          <NavLink key={url} to={url} end>
            <Icon size={20} />
            {label}
          </NavLink>
        ))}
      </nav>
    </>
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
    queryKey: ["/api/session"],
    queryFn: async ({ signal }) => {
      try {
        return await api<Session>("/api/session", { signal });
      } catch (e) {
        if (e instanceof ApiError && e.status === 401) return null;
        throw e;
      }
    },
  });
  const account = session.data?.username;
  useEffect(() => () => {
    if (account) clearVideoTasks();
  }, [account]);
  if (session.isPending) return <Startup />;
  if (session.isError)
    return (
      <Problem retry={() => session.refetch()}>
        {message(session.error)}
      </Problem>
    );
  if (!session.data) return <Auth site={site.data || {}} />;
  return (
    <ProviderRouteSettings
      key={session.data.username}
      username={session.data.username}
      site={site.data?.providerRoutes}
    >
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
              <Route path="/watch-room" element={<WatchTogetherRoute />} />
              <Route path="/nas" element={<NasLibrary />} />
              <Route path="/openlist" element={<CloudLibrary kind="openlist" />} />
              <Route path="/xiaoya" element={<CloudLibrary kind="xiaoya" />} />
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
      <App />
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
