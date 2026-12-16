import { CherryPurchase } from "./CherryPurchase";
import { useQuery } from "@tanstack/react-query";
import { useId, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Crown, FileBadge, HardDrive, Info, Layers, Settings, ShieldCheck, Trash2, Upload } from "lucide-react";
import { TabPanel } from "react-aria-components";
import { useSearchParams } from "react-router-dom";
import { api, ApiError, client, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import SettingsTabs from "./SettingsTabs";
import { useLang, useText } from "./preferences";
import { sessionKey } from "./sessionScope";
import { includedLicenseDomains, refreshSiteLicenseGate } from "./SiteLicenseGate";
import { Button, Problem, Waiting } from "./ui";

const licensePath = "/api/license";
const maxLicenseBytes = 4096;
export const maxReminderDays = 365;
export const secondsPerDay = 86_400;
export const maxTimeout = 2_147_000_000;
export const licenseSettingsPath = "/admin?section=about&license=settings";

type Copy = [zh: string, en: string];
type Edition = "selfhost" | "professional" | "ultimate";
type LicenseStatus = "included" | "active" | "expired" | "invalid" | "domainMismatch";
export type License = {
  edition: Edition;
  licensedEdition: Edition | null;
  status: LicenseStatus;
  userCount: number;
  userLimit: number | null;
  childCount: number;
  childLimit: number | null;
  expiresAt: number | null;
  serverTime: number;
  reminderDays: number;
  licenseId: string | null;
  email: string | null;
  domain: string | null;
  currentDomain: string | null;
  canInstall: boolean;
  canRemove: boolean;
};

const editions: Record<Edition, Copy> = {
  selfhost: ["自托管版", "Selfhost Edition"],
  professional: ["专业版", "Professional Edition"],
  ultimate: ["旗舰版", "Ultimate Edition"],
};

const editionLimits: [Edition, Copy][] = [
  ["selfhost", [
    "最多 20 个账号。家长控制仅在专业版和旗舰版提供。永久有效，域名自行配置。支持手动和批量缓存及完整缓存播放，最多同时运行 2 个缓存任务。不支持边下边播和自动缓存。",
    "Up to 20 accounts. Parental controls require Professional or Ultimate. Never expires. Use your own domain. Manual and batch caching and playback of completed caches are included, with up to 2 simultaneous cache jobs. Progressive playback and automatic caching are unavailable.",
  ]],
  ["professional", [
    "最多 200 个账号。支持家长控制，最多可使用 5 个儿童账号。授权有到期日期，须绑定一个精确主机名。支持边下边播和自动缓存，最多同时运行 8 个缓存任务。",
    "Up to 200 accounts. Parental controls support up to 5 child accounts. Has an expiry date and requires one exact hostname. Stream while caching, start caches automatically, and run up to 8 cache jobs at once.",
  ]],
  ["ultimate", [
    "账号总数无上限。支持家长控制，儿童账号数无上限。授权有到期日期，可绑定一个具体域名，也可用 * 允许任意域名。支持边下边播和自动缓存，不设授权并发上限。",
    "Unlimited total accounts. Parental controls support unlimited child accounts. Has an expiry date and allows one exact hostname or any domain (*). Stream while caching and start caches automatically without an edition limit on concurrent cache jobs.",
  ]],
];

const statuses: Record<LicenseStatus, Copy> = {
  included: ["默认版本", "Included"],
  active: ["已激活", "Active"],
  expired: ["授权已过期", "License expired"],
  invalid: ["授权无效", "Invalid license"],
  domainMismatch: ["授权域名不匹配", "License domain mismatch"],
};

const editionIcons = { selfhost: HardDrive, professional: ShieldCheck, ultimate: Crown };
const missingFile: Copy = ["请选择 .vk 授权文件。", "Choose a .vk license file."];
const largeFile: Copy = ["请选择不超过 4,096 字节的 .vk 文件。", "Choose a .vk file of 4,096 bytes or less."];

function validateFile(file: File): Copy | undefined {
  if (!file.name.toLowerCase().endsWith(".vk")) return missingFile;
  if (file.size === 0) return ["文件为空，请重新选择。", "The file is empty. Choose another file."];
  if (file.size > maxLicenseBytes) return largeFile;
}

type LicenseAction = "import" | "remove" | "reminder";

function actionError(action: LicenseAction, code?: string, status?: number): Copy {
  switch (code) {
    case "LICENSE_INVALID":
      return ["请选择有效的 LUNE .vk 授权文件。", "Choose a valid LUNE .vk license file."];
    case "LICENSE_EXPIRED":
      return ["这份授权已过期，请选择仍在有效期内的文件。", "This license has expired. Choose a current license file."];
    case "LICENSE_DOMAIN_MISMATCH":
      return action === "import"
        ? ["请选择适用于当前域名的授权文件。", "Choose a license file that covers the current domain."]
        : ["请从授权域名打开本站，再管理授权。", "Open this site at an authorized address to manage the license."];
    case "LICENSE_STORAGE":
      return ["服务器无法更新授权，请稍后重试。", "The server could not update the license. Try again shortly."];
    case "LICENSE_USER_LIMIT":
      return ["当前账号超过自托管版的 20 个名额。请先调整账号数量。", "This site exceeds the Selfhost limit of 20 accounts. Adjust the account count first."];
    case "LICENSE_CHILD_LIMIT":
      return ["当前儿童账号超过自托管版的 1 个名额。请先调整儿童账号数量。", "This site exceeds the Selfhost limit of one child account. Adjust the child account count first."];
    case "LICENSE_REMINDER_DAYS":
      return ["请输入 0 至 365 之间的整数。", "Enter a whole number from 0 to 365."];
    case "LICENSE_TOO_LARGE":
      return largeFile;
  }
  switch (status) {
    case 401:
      return ["请重新登录后管理授权。", "Sign in again to manage the license."];
    case 403:
      return ["请以站点所有者身份管理授权。", "Sign in as the site owner to manage the license."];
    case 409:
      return ["当前账号已切换。请以站点所有者身份重试。", "The active account changed. Try again as the site owner."];
    case 413:
      return largeFile;
    case 415:
      return missingFile;
  }
  return action === "import" ? ["导入授权失败，请重试。", "The license could not be imported. Try again."]
    : action === "remove" ? ["移除授权失败，请重试。", "The license could not be removed. Try again."]
    : ["提醒设置保存失败，请重试。", "The reminder could not be saved. Try again."];
}

function isActiveOwner(username: string) {
  const current = client.getQueryData<Session | null>(sessionKey);
  return current?.username === username && current.role === "owner";
}

function LicenseSettings({ license, username, onChanged, onReminder, onDismiss }: {
  license: License;
  username: string;
  onChanged: (license: License, action: "import" | "remove") => Promise<void>;
  onReminder: (days: number) => Promise<void>;
  onDismiss: () => void;
}) {
  const t = useText();
  const [confirm, setConfirm] = useState(false);
  const [file, setFile] = useState<File>();
  const [busy, setBusy] = useState<LicenseAction>();
  const [feedback, setFeedback] = useState<{ action: LicenseAction; copy: Copy; error?: boolean }>();
  const [days, setDays] = useState(String(license.reminderDays));
  const fileHint = useId();
  const fileError = useId();
  const reminderId = useId();
  const reminderHint = useId();
  const confirmHint = useId();
  const input = useRef<HTMLInputElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const remove = useRef<HTMLButtonElement>(null);
  const removalStarted = useRef(false);
  useLayoutEffect(() => {
    if (confirm) {
      removalStarted.current = true;
      cancel.current?.focus();
    } else if (removalStarted.current) {
      remove.current?.focus();
    }
  }, [confirm]);

  function fail(action: LicenseAction, copy: Copy) {
    setFeedback({ action, copy, error: true });
  }

  async function mutate(action: LicenseAction, run: (headers: Record<string, string>) => Promise<void>) {
    if (busy) return;
    if (!isActiveOwner(username)) return fail(action, actionError(action, undefined, 409));
    setBusy(action);
    setFeedback(undefined);
    try {
      await run({ "X-Lune-User": username });
    } catch (error) {
      const code = error instanceof ApiError ? error.message : undefined;
      if (code === "LICENSE_DOMAIN_MISMATCH") void refreshSiteLicenseGate();
      if (code === "LICENSE_STORAGE") void client.invalidateQueries({ queryKey: [licensePath] });
      fail(action, actionError(action, code, error instanceof ApiError ? error.status : undefined));
    } finally {
      setBusy(undefined);
    }
  }

  function install(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const invalid = file ? validateFile(file) : missingFile;
    if (!file || invalid) {
      fail("import", invalid ?? missingFile);
      input.current?.focus();
      return;
    }
    void mutate("import", async (headers) => {
      const updated = await api<License>(licensePath, {
        method: "PUT",
        headers: { ...headers, "Content-Type": "application/octet-stream" },
        body: file,
      });
      await onChanged(updated, "import");
    });
  }

  function saveReminder(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void mutate("reminder", async (headers) => {
      const saved = await api<{ reminderDays: number }>(`${licensePath}/reminder`, {
        method: "PUT", headers, body: JSON.stringify({ reminderDays: Number(days) }),
      });
      await onReminder(saved.reminderDays);
      setFeedback({ action: "reminder", copy: ["提醒设置已保存。", "Reminder saved."] });
    });
  }

  function message(action: LicenseAction, id?: string) {
    const entry = feedback?.action === action ? feedback : undefined;
    return <p id={id} className="site-license-message" role={entry?.error ? "alert" : "status"}>
      {entry && t(...entry.copy)}
    </p>;
  }

  return <IdentityDialog
    title={confirm ? t("移除授权？", "Remove this license?") : t("授权设置", "License settings")}
    onDismiss={onDismiss}
    busy={!!busy}
    className="site-license-settings"
  >
    {confirm ? <>
      <p id={confirmHint}>{t(
        "站点将恢复为自托管版，现有账号和观看记录会保留。可随时导入授权重新启用付费版本。",
        "The site will return to Selfhost. Existing accounts and watch history are kept. You can import a license to enable a paid edition again.",
      )}</p>
      {message("remove")}
      <footer>
        <Button ref={cancel} className="secondary" disabled={!!busy} onPress={() => { setConfirm(false); setFeedback(undefined); }}>
          {t("取消", "Cancel")}
        </Button>
        <Button className="identity-danger" disabled={!!busy} aria-describedby={confirmHint} onPress={() => {
          void mutate("remove", async (headers) => {
            const updated = await api<License>(licensePath, { method: "DELETE", headers });
            await onChanged(updated, "remove");
          });
        }}>{busy === "remove" ? t("正在移除…", "Removing…") : t("确认移除", "Remove license")}</Button>
      </footer>
    </> : <>
      <CherryPurchase renew={async () => {
        if (!isActiveOwner(username)) throw Error();
        return api(licensePath + "/renewal", { method: "POST", headers: { "X-Lune-User": username } });
      }} owner={username} host={license.currentDomain || location.hostname} email={license.email || ""} install={(body) => mutate("import", async (headers) => {
        const updated = await api<License>(licensePath, {
          method: "PUT", headers: { ...headers, "Content-Type": "application/octet-stream" }, body,
        });
        await onChanged(updated, "import");
      })} />
      <form className="site-license-setting" aria-label={t("导入授权", "Import license")} onSubmit={install}>
        <h3>{t("导入授权", "Import license")}</h3>
        <p id={fileHint}>{t("选择 .vk 文件以升级或续期。", "Choose a .vk file to upgrade or renew.")}</p>
        <div className="site-license-setting-actions">
          <label className="secondary site-license-picker" aria-disabled={!!busy}>
            <Upload size={16} aria-hidden="true" />
            {t("选择文件", "Choose file")}
            <input ref={input} type="file" name="license" accept=".vk" disabled={!!busy}
              aria-describedby={`${fileHint} ${fileError}`} aria-invalid={feedback?.action === "import" && feedback.error}
              onChange={(event) => {
                const selected = event.currentTarget.files?.[0];
                const invalid = selected && validateFile(selected);
                setFile(selected);
                if (invalid) fail("import", invalid);
                else setFeedback(undefined);
              }} />
          </label>
          {file && <Button className="primary" type="submit" disabled={!!busy}>
            {busy === "import" ? t("正在导入…", "Importing…") : t("导入", "Import")}
          </Button>}
        </div>
        {file && <p className="site-license-filename" role="status">{file.name}</p>}
        {message("import", fileError)}
        <a className="text-action" href="mailto:fnme@duck.com">{t("邮件申请授权", "Request a license by email")}</a>
      </form>
      <form className="site-license-setting" aria-label={t("到期提醒", "Expiry reminder")} onSubmit={saveReminder}>
        <h3><label htmlFor={reminderId}>{t("提前提醒天数", "Days before expiry")}</label></h3>
        <p id={reminderHint}>{t("填 0 只在授权到期时提醒。", "Use 0 to get a reminder when the license expires.")}</p>
        <div className="site-license-setting-actions">
          <input id={reminderId} name="reminderDays" type="number" inputMode="numeric" min={0} max={maxReminderDays}
            step={1} required value={days} disabled={!!busy} aria-describedby={reminderHint}
            onChange={(event) => { setDays(event.currentTarget.value); setFeedback(undefined); }} />
          <Button className="secondary" type="submit" disabled={!!busy || days === String(license.reminderDays)}>
            {busy === "reminder" ? t("正在保存…", "Saving…") : t("保存", "Save")}
          </Button>
        </div>
        {message("reminder")}
      </form>
      {license.canRemove && <div className="site-license-setting">
        <Button ref={remove} className="identity-danger" disabled={!!busy} onPress={() => { setConfirm(true); setFeedback(undefined); }}>
          <Trash2 size={16} aria-hidden="true" />{t("移除当前授权", "Remove current license")}
        </Button>
      </div>}
    </>}
  </IdentityDialog>;
}

function LicenseFacts({ license, owner }: { license: License; owner: boolean }) {
  const t = useText();
  const locale = useLang() === "zh" ? "zh-CN" : "en";
  const expiry = license.expiresAt === null ? null : new Date(license.expiresAt * 1000);

  function usage(count: number, limit: number | null) {
    const used = count.toLocaleString(locale);
    if (limit === null) return t(`${used} 个，无上限`, `${used} used, unlimited`);
    const cap = limit.toLocaleString(locale);
    return t(`${used} / ${cap}`, `${used} of ${cap}`);
  }

  return (
    <dl className="site-license-facts">
      <div>
        <dt>{t("账号总数（不含站点所有者）", "Total accounts (excludes site owner)")}</dt>
        <dd>{usage(license.userCount, license.userLimit)}</dd>
      </div>
      <div>
        <dt>{t("儿童账号", "Child accounts")}</dt>
        <dd>{usage(license.childCount, license.childLimit)}</dd>
      </div>
      <div>
        <dt>{t("授权有效期", "License expiry")}</dt>
        <dd>{expiry && Number.isFinite(expiry.getTime()) ? (
          <time dateTime={expiry.toISOString()}>
            {expiry.toLocaleString(locale, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", timeZoneName: "short" })}
          </time>
        ) : expiry ? t("日期不可用", "Date unavailable") : t("永久有效", "Never expires")}</dd>
      </div>
      {license.licensedEdition && license.licensedEdition !== license.edition && (
        <div>
          <dt>{t("签发版本", "Licensed edition")}</dt>
          <dd>{t(...editions[license.licensedEdition])}</dd>
        </div>
      )}
      <div>
        <dt>{t("当前域名", "Current domain")}</dt>
        <dd>{license.currentDomain || location.hostname}</dd>
      </div>
      <div>
        <dt>{t("授权域名", "Licensed domain")}</dt>
        <dd>{license.domain === "*" ? t("不限域名（*）", "Any domain (*)") : license.domain || t("自行配置", "Set by the site owner")}</dd>
      </div>
      {owner && license.email && (
        <div className="site-license-wide">
          <dt>{t("授权邮箱", "License email")}</dt>
          <dd>{license.email}</dd>
        </div>
      )}
    </dl>
  );
}

function LicenseInfo({ children, onDismiss }: { children: ReactNode; onDismiss: () => void }) {
  const t = useText();
  const title = t("授权信息", "License information");
  return (
    <IdentityDialog title={title} onDismiss={onDismiss} className="site-license-info">
      <SettingsTabs compact label={title} defaultSelectedKey="current" items={[
        { id: "current", label: t("当前站点授权", "Current site license"), icon: FileBadge },
        { id: "editions", label: t("版本差异", "Compare editions"), icon: Layers },
      ]}>
        <TabPanel id="current" className="site-license-panel" shouldForceMount>{children}</TabPanel>
        <TabPanel id="editions" className="site-license-panel" shouldForceMount>
          <dl className="site-edition-guide">
            {editionLimits.map(([edition, copy]) => (
              <div key={edition}>
                <dt>{t(...editions[edition])}</dt>
                <dd>{t(...copy)}</dd>
              </div>
            ))}
          </dl>
          <p>{t(
            `绑定主机名的授权也允许${includedLicenseDomains[0]}。域名限制在授权到期后仍然有效。`,
            `${includedLicenseDomains[1]} are also allowed with a hostname-bound license. The domain restriction remains after expiry.`,
          )}</p>
        </TabPanel>
      </SettingsTabs>
    </IdentityDialog>
  );
}

function licenseKey(session: Session) {
  return [licensePath, session.username, session.role];
}

export function useSiteLicense(session: Session) {
  return useQuery({
    queryKey: licenseKey(session),
    queryFn: ({ signal }) => api<License>(licensePath, { signal, cache: "no-store" }),
    staleTime: 30_000,
    refetchOnWindowFocus: "always",
    refetchInterval: ({ state: { data, dataUpdatedAt } }) => {
      if (!data?.canInstall || data.status !== "active" || !data.expiresAt) return false;
      const reminderAt = data.expiresAt - data.reminderDays * secondsPerDay;
      const next = reminderAt > data.serverTime ? reminderAt : data.expiresAt;
      const elapsed = Date.now() - dataUpdatedAt;
      return Math.min(maxTimeout, Math.max(1_000, (next - data.serverTime) * 1_000 - elapsed));
    },
  });
}

export default function SiteLicense({ session }: { session: Session }) {
  const t = useText();
  const heading = useId();
  const [showInfo, setShowInfo] = useState(false);
  const [result, setResult] = useState<Copy>();
  const [params, setParams] = useSearchParams();
  const owner = session.role === "owner";
  const queryKey = licenseKey(session);
  const view = useSiteLicense(session);
  const license = view.data;
  const EditionIcon = license && editionIcons[license.edition];
  const canManage = owner && license?.canInstall;
  const showSettings = canManage && params.get("license") === "settings";
  const queryFeedback = view.isPending ? <Waiting>{t("正在读取授权…", "Loading license details…")}</Waiting>
    : view.isError ? <Problem retry={view.refetch}>{t("无法读取最新授权信息。", "Could not load the latest license details.")}</Problem>
    : null;

  function settings(open: boolean) {
    const next = new URLSearchParams(params);
    if (open) next.set("license", "settings");
    else next.delete("license");
    setParams(next, { replace: true });
  }

  async function update(updateLicense: (current: License | undefined) => License | undefined) {
    if (!isActiveOwner(session.username)) return;
    await client.cancelQueries({ queryKey, exact: true });
    if (isActiveOwner(session.username)) client.setQueryData(queryKey, updateLicense);
  }

  async function changed(updated: License, action: "import" | "remove") {
    void refreshSiteLicenseGate();
    void client.invalidateQueries({ queryKey: ["/api/server-config"] });
    await update(() => updated);
    setResult(action === "import" ? ["授权已导入。", "License imported."] : ["已恢复为自托管版。", "Selfhost edition restored."]);
    settings(false);
  }

  return (
    <section className="site-license" data-edition={license?.edition} aria-labelledby={heading}>
      <header className="site-license-header">
        <h2 id={heading}>{t("站点授权", "Site license")}</h2>
        <div className="site-license-header-actions">
          <Button
            className="icon-btn"
            type="button"
            aria-label={t("授权信息", "License information")}
            aria-haspopup="dialog"
            onPress={() => setShowInfo(true)}
          >
            <Info size={18} aria-hidden="true" />
          </Button>
          {canManage && <Button
            className="icon-btn"
            type="button"
            aria-label={t("授权设置", "License settings")}
            aria-haspopup="dialog"
            onPress={() => { setResult(undefined); settings(true); }}
          ><Settings size={18} aria-hidden="true" /></Button>}
        </div>
      </header>
      {queryFeedback}
      {license && EditionIcon && (
        <div className="site-license-summary">
          <p className="site-license-edition" key={license.edition}>
            <span className="site-license-edition-mark" aria-hidden="true"><EditionIcon size={21} /></span>
            {t(...editions[license.edition])}
          </p>
          <span className="site-license-status" data-status={license.status}>{t(...statuses[license.status])}</span>
        </div>
      )}
      <p className="site-license-result" role="status">{result && t(...result)}</p>
      {showInfo && <LicenseInfo onDismiss={() => setShowInfo(false)}>
        {queryFeedback}
        {license && <LicenseFacts license={license} owner={owner} />}
      </LicenseInfo>}
      {showSettings && license && <LicenseSettings
        license={license}
        username={session.username}
        onChanged={changed}
        onReminder={async (reminderDays) => {
          await update(current => current && { ...current, reminderDays });
          void client.invalidateQueries({ queryKey, exact: true });
        }}
        onDismiss={() => settings(false)}
      />}
    </section>
  );
}
