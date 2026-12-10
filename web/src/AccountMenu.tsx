import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Dialog, DialogTrigger, Heading, Popover } from "react-aria-components";
import { usePluginEnabled } from "./plugins";
import { Link, useLocation } from "react-router-dom";
import {
  ArrowLeft,
  Bell,
  Check,
  ChevronRight,
  Clapperboard,
  Download,
  HardDrive,
  Languages,
  LogOut,
  Magnet,
  Network,
  Palette as PaletteIcon,
  Puzzle,
  Search,
  Settings2,
  ShieldCheck,
  SlidersHorizontal,
  Tv,
  Users,
  X,
} from "lucide-react";
import {
  setPreference,
  useLang,
  useMode,
  usePalette,
  useText,
  type Palette,
  type ThemeMode,
} from "./preferences";
import { Button, Problem } from "./ui";
import { useApi, type Session } from "./api";
import { ProfileAvatar, ProfileName } from "./ProfileIdentity";
import { useViewPreferences } from "./viewPreferences";
import { useTracking } from "./Tracking";

function AppearanceChoices() {
  const t = useText(),
    mode = useMode(),
    palette = usePalette(),
    views = useViewPreferences(),
    id = useId();
  const modes: [ThemeMode, string][] = [
    ["system", t("跟随系统", "System")],
    ["light", t("浅色", "Light")],
    ["dark", t("深色", "Dark")],
  ];
  const colors: [Palette, string][] = [
    ["moon", t("月光", "Moonlight")],
    ["tide", t("潮汐", "Tide")],
    ["amber", t("琥珀", "Amber")],
  ];
  const layouts = [
    {
      name: "catalogView",
      label: t("片库视图", "Library view"),
      alternate: t("海报墙", "Poster wall"),
      active: views?.overrides.catalogView ?? null,
      mode: "posters",
      choose: (enabled: boolean | null) => views?.choose({ setting: "catalogView", mode: enabled === null ? null : enabled ? "posters" : "standard" }),
    },
    {
      name: "playerView",
      label: t("播放页布局", "Player layout"),
      alternate: t("简洁", "Compact"),
      active: views?.overrides.playerView ?? null,
      mode: "compact",
      choose: (enabled: boolean | null) => views?.choose({ setting: "playerView", mode: enabled === null ? null : enabled ? "compact" : "standard" }),
    },
  ];
  return (
    <>
      <fieldset>
        <legend>{t("显示模式", "Display mode")}</legend>
        <div className="mode-options">
          {modes.map(([key, label]) => (
            <label key={key}>
              <input
                type="radio"
                name={`${id}-mode`}
                checked={key === mode}
                onChange={() => setPreference("theme", key)}
              />
              <span>{label}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <fieldset>
        <legend>{t("配色", "Color palette")}</legend>
        <div className="color-options">
          {colors.map(([key, label]) => (
            <label key={key}>
              <input
                type="radio"
                name={`${id}-palette`}
                checked={key === palette}
                onChange={() => setPreference("palette", key)}
              />
              <i data-swatch={key} aria-hidden />
              <span>{label}</span>
              {key === palette && <Check size={17} aria-hidden />}
            </label>
          ))}
        </div>
      </fieldset>
      {views && layouts.map(({ name, label, alternate, active, mode, choose }) => (
        <fieldset key={name}>
          <legend>{label}</legend>
          <div className="mode-options">
            {[
              { value: null, name: t("跟随站点", "Follow site") },
              { value: "standard", name: t("标准", "Standard") },
              { value: mode, name: alternate },
            ].map((option) => (
              <label key={String(option.value)}>
                <input
                  type="radio"
                  name={`${id}-${name}`}
                  checked={active === option.value}
                  disabled={views.disabled}
                  onChange={() => choose(option.value === null ? null : option.value === mode)}
                />
                <span>{option.name}</span>
              </label>
            ))}
          </div>
        </fieldset>
      ))}
    </>
  );
}

function LanguageButton({ labeled = false }: { labeled?: boolean }) {
  const lang = useLang(),
    t = useText();
  const switchLabel = t("切换至英文", "Switch to Chinese");
  return (
    <button
      type="button"
      className={labeled ? "account-action" : "icon-btn"}
      title={switchLabel}
      aria-label={switchLabel}
      onClick={() => setPreference("language", lang === "zh" ? "en" : "zh")}
    >
      <Languages size={18} aria-hidden />
      {labeled && switchLabel}
    </button>
  );
}

export function Preferences() {
  const t = useText(),
    [pointer, setPointer] = useState(false);
  return (
    <div className="preferences">
      <LanguageButton />
      <DialogTrigger>
        <Button
          className="icon-btn"
          aria-label={t("外观", "Appearance")}
          onPress={(event) =>
            setPointer(
              event.pointerType !== "keyboard" &&
                event.pointerType !== "virtual",
            )
          }
        >
          <PaletteIcon size={18} aria-hidden />
        </Button>
        <Popover className="settings-popover" placement="bottom end" offset={6}>
          <Dialog
            className="appearance-panel"
            data-motion={pointer || undefined}
          >
            {({ close }) => (
              <>
                <header className="appearance-title">
                  <Heading slot="title">{t("外观", "Appearance")}</Heading>
                  <Button
                    className="icon-btn"
                    onPress={close}
                    aria-label={t("关闭外观", "Close appearance")}
                  >
                    <X size={17} aria-hidden />
                  </Button>
                </header>
                <AppearanceChoices />
              </>
            )}
          </Dialog>
        </Popover>
      </DialogTrigger>
    </div>
  );
}

function AccountGroup({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <div className="account-group" role="group" aria-labelledby={id}>
      <h3 id={id}>{title}</h3>
      {children}
    </div>
  );
}

type AccountProps = { user: Session; logout: () => void; error: string };

function AccountPanel({
  user,
  logout,
  error,
  pointer,
  unread,
  unreadLabel,
}: AccountProps & { pointer: boolean; unread: number; unreadLabel: string }) {
  const t = useText(),
    [appearance, setAppearance] = useState(false);
  const nas = usePluginEnabled("nas-library");
  const openlist = usePluginEnabled("openlist");
  const xiaoya = usePluginEnabled("xiaoya");
  const dropbox = usePluginEnabled("dropbox");
  const pan123 = usePluginEnabled("pan123");
  const watchTogether = usePluginEnabled("watch-together");
  const parental = usePluginEnabled("parental-control");
  const resourceSearch = usePluginEnabled("resource-search");
  const magnet = usePluginEnabled("magnet-player");
  const downloads = usePluginEnabled("qbittorrent");
  const videoDownloads = useApi<{ download: boolean }>("/api/player-tools/capabilities");
  const location = useLocation();
  const profileSection = new URLSearchParams(location.search).get("section");
  function current(path: string, section: string | null = null) {
    return location.pathname === path && (path !== "/play-stats" || section === profileSection) ? "page" : undefined;
  }
  const back = useRef<HTMLButtonElement>(null),
    open = useRef<HTMLButtonElement>(null);
  const focusAfterSwitch = useRef(false);
  function switchView(next: boolean) {
    focusAfterSwitch.current = true;
    setAppearance(next);
  }
  useLayoutEffect(() => {
    if (focusAfterSwitch.current) {
      (appearance ? back : open).current?.focus();
      focusAfterSwitch.current = false;
    }
  }, [appearance]);
  return (
    <Dialog
      className={appearance ? "appearance-panel" : "account-panel"}
      aria-label={
        appearance ? t("外观", "Appearance") : t("账户菜单", "Account menu")
      }
      data-motion={pointer || undefined}
    >
      {({ close }) =>
        appearance ? (
          <div
            onKeyDownCapture={(event) => {
              if (event.key === "Escape") {
                event.stopPropagation();
                event.preventDefault();
                switchView(false);
              }
            }}
          >
            <header className="appearance-title appearance-back">
              <button
                className="icon-btn"
                ref={back}
                onClick={() => switchView(false)}
                aria-label={t("返回账户菜单", "Back to account menu")}
              >
                <ArrowLeft size={18} aria-hidden />
              </button>
              <Heading slot="title">{t("外观", "Appearance")}</Heading>
            </header>
            <AppearanceChoices />
          </div>
        ) : (
          <>
            <Link
              className="account-profile-link"
              to="/play-stats" aria-current={current("/play-stats")}
              onClick={close}
            >
              <ProfileAvatar user={user} size={34} />
              <span>
                <strong>
                  <ProfileName user={user} />
                </strong>
                <small>{t("个人资料", "Profile")}</small>
              </span>
              <ChevronRight
                size={16}
                className="account-trailing"
                aria-hidden
              />
            </Link>
            <Link
              className="account-action"
              to="/play-stats?section=tracking"
              aria-current={current("/play-stats", "tracking")}
              onClick={close}
            >
              <Bell size={18} aria-hidden />
              {t("追更与提醒", "Reminders")}
              {unread > 0 && (
                <>
                  <span className="account-trailing account-unread-count" aria-hidden="true">{unread}</span>
                  <span className="sr-only"> {unreadLabel}</span>
                </>
              )}
            </Link>
            <AccountGroup title={t("偏好设置", "Preferences")}>
              <Link
                className="account-action"
                to="/play-stats?section=account"
                aria-current={current("/play-stats", "account")}
                onClick={close}
              >
                <Settings2 size={18} aria-hidden />
                {t("账号设置", "Account settings")}
              </Link>
              <LanguageButton labeled />
              <button
                type="button"
                className="account-action"
                ref={open}
                onClick={() => switchView(true)}
              >
                <PaletteIcon size={18} aria-hidden />
                {t("外观", "Appearance")}
                <ChevronRight
                  size={16}
                  className="account-trailing"
                  aria-hidden
                />
              </button>
              <Link
                className="account-action"
                to="/play-stats?section=settings" aria-current={current("/play-stats", "settings")}
                onClick={close}
              >
                <SlidersHorizontal size={18} aria-hidden />
                {t("数据与图片线路", "Data and image routes")}
              </Link>
            </AccountGroup>
            <AccountGroup title={t("播放与扩展", "Playback and extensions")}>
              {!user.admin && (
                <Link className="account-action" to="/playback-sources" aria-current={current("/playback-sources")} onClick={close}>
                  <Clapperboard size={18} aria-hidden />
                  {t("我的播放源", "My playback sources")}
                </Link>
              )}
              {resourceSearch && <Link className="account-action" to="/resources" aria-current={current("/resources")} onClick={close}>
                <Search size={18} aria-hidden />{t("资源搜索", "Resource search")}
              </Link>}
              {magnet && <Link className="account-action" to="/magnet" aria-current={current("/magnet")} onClick={close}>
                <Magnet size={18} aria-hidden />{t("磁力播放", "Magnet player")}
              </Link>}
              {(downloads || openlist || videoDownloads.data?.download) && <Link className="account-action" to="/downloads" aria-current={current("/downloads")} onClick={close}>
                <Download size={18} aria-hidden />{t("下载", "Downloads")}
              </Link>}
              {watchTogether && (
                <Link
                  className="account-action"
                  to="/watch-room"
                  aria-current={current("/watch-room")}
                  onClick={close}
                >
                  <Users size={18} aria-hidden />
                  {t("一起看", "Watch together")}
                </Link>
              )}
              {nas && <Link className="account-action" to="/nas" aria-current={current("/nas")} onClick={close}>
                <HardDrive size={18} aria-hidden />{t("本地片库", "Local library")}
              </Link>}
              {openlist && <Link className="account-action" to="/openlist" aria-current={current("/openlist")} onClick={close}>
                <Network size={18} aria-hidden />{t("OpenList 影库", "OpenList library")}
              </Link>}
              {xiaoya && <Link className="account-action" to="/xiaoya" aria-current={current("/xiaoya")} onClick={close}>
                <Network size={18} aria-hidden />{t("小雅影库", "Xiaoya library")}
              </Link>}
              {dropbox && <Link className="account-action" to="/dropbox" aria-current={current("/dropbox")} onClick={close}>
                <Network size={18} aria-hidden />{t("Dropbox 影库", "Dropbox library")}
              </Link>}
              {pan123 && <Link className="account-action" to="/pan123" aria-current={current("/pan123")} onClick={close}>
                <Network size={18} aria-hidden />{t("123 云盘影库", "123 Cloud Drive library")}
              </Link>}
              <Link className="account-action" to="/emby" aria-current={current("/emby")} onClick={close}>
                <Network size={18} aria-hidden />
                {t("媒体服务器", "Media servers")}
              </Link>
              <Link className="account-action" to="/tvbox" aria-current={current("/tvbox")} onClick={close}>
                <Tv size={18} aria-hidden />
                {t("电视订阅", "TV subscriptions")}
              </Link>
              <Link className="account-action" to="/plugins" aria-current={current("/plugins")} onClick={close}>
                <Puzzle size={18} aria-hidden />
                {t("插件", "Plugins")}
              </Link>
            </AccountGroup>
            <div className="account-session">
              {user.role === "owner" && parental && (
                <Link className="account-action" to="/parental-control" aria-current={current("/parental-control")} onClick={close}>
                  <ShieldCheck size={18} aria-hidden />{t("家长控制", "Parental controls")}
                </Link>
              )}
              {user.admin && (
                <Link className="account-action" to="/admin" aria-current={current("/admin")} onClick={close}>
                  <Settings2 size={18} aria-hidden />
                  {t("站点管理", "Administration")}
                </Link>
              )}
              <button type="button" className="account-action" onClick={logout}>
                <LogOut size={18} aria-hidden />
                {t("退出登录", "Sign out")}
              </button>
            </div>
            {error && <Problem>{error}</Problem>}
          </>
        )
      }
    </Dialog>
  );
}

export function AccountMenu(props: AccountProps) {
  const t = useText(),
    [pointer, setPointer] = useState(false);
  const inbox = useTracking();
  const unread = Object.values(inbox.data?.notifications ?? {}).filter((notice) => !notice.read).length;
  const description = useId();
  const unreadLabel = t(`${unread} 条未读提醒`, `${unread} unread ${unread === 1 ? "reminder" : "reminders"}`);
  return (
    <DialogTrigger>
      <Button
        className="icon-btn account-menu-trigger"
        aria-label={t("账户菜单", "Account menu")}
        aria-describedby={unread > 0 ? description : undefined}
        onPress={(event) =>
          setPointer(
            event.pointerType !== "keyboard" && event.pointerType !== "virtual",
          )
        }
      >
        <ProfileAvatar user={props.user} size={24} />
        {unread > 0 && (
          <>
            <span className="account-unread-dot" aria-hidden="true" />
            <span id={description} className="sr-only">{unreadLabel}</span>
          </>
        )}
      </Button>
      <Popover className="settings-popover" placement="bottom end" offset={6}>
        <AccountPanel {...props} pointer={pointer} unread={unread} unreadLabel={unreadLabel} />
      </Popover>
    </DialogTrigger>
  );
}
