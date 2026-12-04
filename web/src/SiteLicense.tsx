import { useQuery } from "@tanstack/react-query";
import { useId, useRef, useState, type FormEvent } from "react";
import { Info, Upload } from "lucide-react";
import { api, client, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import { useLang, useText } from "./preferences";
import { sessionKey } from "./sessionScope";
import { includedLicenseDomains, refreshSiteLicenseGate } from "./SiteLicenseGate";
import { Button, Problem, Waiting } from "./ui";

const licensePath = "/api/license";
const maxLicenseBytes = 4096;

type Copy = [zh: string, en: string];
type Edition = "selfhost" | "professional" | "ultimate";
type LicenseStatus = "included" | "active" | "expired" | "invalid" | "domainMismatch";
type License = {
  edition: Edition;
  licensedEdition: Edition | null;
  status: LicenseStatus;
  userCount: number;
  userLimit: number | null;
  childCount: number;
  childLimit: number | null;
  expiresAt: number | null;
  email: string | null;
  domain: string | null;
  currentDomain: string | null;
  canInstall: boolean;
};

const editions: Record<Edition, Copy> = {
  selfhost: ["Selfhost 版", "Selfhost Edition"],
  professional: ["专业版", "Professional Edition"],
  ultimate: ["旗舰版", "Ultimate Edition"],
};

const editionLimits: [Edition, Copy][] = [
  ["selfhost", ["最多 20 个账号，其中儿童账号最多 1 个。永久有效，域名自行配置。", "Up to 20 accounts total, with a limit of 1 child account. Never expires. Use your own domain."]],
  ["professional", [
    "最多 200 个账号，其中儿童账号最多 5 个。授权有到期日期，须绑定一个精确主机名。",
    "Up to 200 accounts total, with a limit of 5 child accounts. Has an expiry date and requires one exact hostname.",
  ]],
  ["ultimate", [
    "账号总数和儿童账号数均无上限。授权有到期日期，可绑定一个具体域名，也可用 * 允许任意域名。",
    "Unlimited total and child accounts. Has an expiry date and allows one exact hostname or any domain (*).",
  ]],
];

const statuses: Record<LicenseStatus, Copy> = {
  included: ["默认版本", "Included"],
  active: ["已激活", "Active"],
  expired: ["授权已过期", "License expired"],
  invalid: ["授权无效", "Invalid license"],
  domainMismatch: ["授权域名不匹配", "License domain mismatch"],
};

type ImportError = { kind: "file" | "request"; copy: Copy };
type ImportFeedback = ImportError | { kind: "uploading" | "success" };

const missingFile: ImportError = { kind: "file", copy: ["请选择 .vk 授权文件。", "Choose a .vk license file."] };
const emptyFile: ImportError = { kind: "file", copy: ["文件为空，请选择有效的 .vk 文件。", "The file is empty. Choose a valid .vk file."] };
const largeFile: ImportError = { kind: "file", copy: ["请选择不超过 4,096 字节的 .vk 文件。", "Choose a .vk file of 4,096 bytes or less."] };

function validateFile(file: File) {
  if (file.size === 0) return emptyFile;
  if (file.size > maxLicenseBytes) return largeFile;
}

function importError(code?: string, status?: number): ImportError {
  switch (code) {
    case "LICENSE_INVALID":
      return { kind: "file", copy: ["请选择有效的 LUNE .vk 授权文件。", "Choose a valid LUNE .vk license file."] };
    case "LICENSE_EXPIRED":
      return { kind: "file", copy: ["这份授权已过期，请选择仍在有效期内的文件。", "This license has expired. Choose a current license file."] };
    case "LICENSE_DOMAIN_MISMATCH":
      return { kind: "file", copy: ["请选择适用于当前域名的授权文件。", "Choose a license file that covers the current domain."] };
    case "LICENSE_STORAGE":
      return { kind: "request", copy: ["服务器无法保存授权，请稍后重试。", "The server could not save the license. Try again shortly."] };
    case "LICENSE_USER_LIMIT":
      return { kind: "request", copy: ["当前账号数超过此版本的上限。请减少账号数量或选择其他版本。", "This edition has a lower account limit than the site needs. Remove accounts or choose another edition."] };
    case "LICENSE_CHILD_LIMIT":
      return { kind: "request", copy: ["当前儿童账号数超过此版本的上限。请减少儿童账号数量或选择其他版本。", "This edition has a lower child account limit than the site needs. Remove child accounts or choose another edition."] };
    case "LICENSE_TOO_LARGE":
      return largeFile;
  }
  switch (status) {
    case 401:
      return { kind: "request", copy: ["请重新登录后导入授权。", "Sign in again to import a license."] };
    case 403:
      return { kind: "request", copy: ["请使用站点所有者账号导入授权。", "Sign in as the site owner to import a license."] };
    case 409:
      return { kind: "request", copy: ["当前账号已切换。请以站点所有者身份重试。", "The active account changed. Try again as the site owner."] };
    case 413:
      return largeFile;
    case 415:
      return { kind: "file", copy: ["请选择 VouchKit .vk 授权文件。", "Choose a VouchKit .vk license file."] };
    default:
      return { kind: "request", copy: ["导入授权失败，请重试。", "The license could not be imported. Try again."] };
  }
}

function isActiveOwner(username: string) {
  const current = client.getQueryData<Session | null>(sessionKey);
  return current?.username === username && current.role === "owner";
}

function LicenseImport({ username, onInstalled }: {
  username: string;
  onInstalled: (license: License) => Promise<void>;
}) {
  const t = useText();
  const fileId = useId();
  const hintId = useId();
  const errorId = useId();
  const input = useRef<HTMLInputElement>(null);
  const [feedback, setFeedback] = useState<ImportFeedback>();
  const busy = feedback?.kind === "uploading";
  const fieldError = feedback?.kind === "file";

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const file = input.current?.files?.[0];
    const invalid = file ? validateFile(file) : missingFile;
    if (!file || invalid) {
      setFeedback(invalid ?? missingFile);
      input.current?.focus();
      return;
    }
    if (!isActiveOwner(username)) {
      setFeedback(importError(undefined, 409));
      return;
    }
    setFeedback({ kind: "uploading" });
    try {
      const response = await fetch(licensePath, {
        method: "PUT",
        credentials: "same-origin",
        headers: {
          "Content-Type": "application/octet-stream",
          "X-Lune-User": username,
        },
        body: file,
      });
      if (!response.ok) {
        const body = await response.json().catch(() => null);
        const code = body?.code ?? body?.error;
        if (code === "LICENSE_DOMAIN_MISMATCH") void refreshSiteLicenseGate();
        setFeedback(importError(code, response.status));
        return;
      }
      void refreshSiteLicenseGate();
      const license: License = await response.json();
      await onInstalled(license);
      form.reset();
      setFeedback({ kind: "success" });
    } catch {
      setFeedback(importError());
    }
  }

  return (
    <form className="site-license-import" aria-label={t("导入授权", "Import license")} method="post" onSubmit={submit}>
      <label htmlFor={fileId}>{t("授权文件", "License file")}</label>
      <p id={hintId}>
        {t("使用 VouchKit .vk 文件升级或续期。文件上限为 4,096 字节。", "Use a VouchKit .vk file to upgrade or renew. Files can be up to 4,096 bytes.")}
      </p>
      <input
        ref={input}
        id={fileId}
        name="license"
        type="file"
        accept=".vk"
        required
        disabled={busy}
        aria-invalid={fieldError}
        aria-describedby={fieldError ? `${hintId} ${errorId}` : hintId}
        onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          setFeedback(file ? validateFile(file) : undefined);
        }}
        onInvalid={(event) => {
          event.preventDefault();
          setFeedback(missingFile);
          event.currentTarget.focus();
        }}
      />
      <p id={errorId} className="site-license-error" role="alert">
        {feedback && "copy" in feedback && t(...feedback.copy)}
      </p>
      <div className="site-license-actions">
        <Button className="primary" type="submit" aria-disabled={busy}>
          <Upload size={16} aria-hidden="true" />
          {t("导入授权", "Import license")}
        </Button>
        <a className="text-action" href="mailto:fnme@duck.com">
          {t("邮件申请授权", "Request a license by email")}
        </a>
        <p role="status">
          {busy && t("正在导入…", "Importing…")}
          {feedback?.kind === "success" && t("授权已导入。", "License imported.")}
        </p>
      </div>
    </form>
  );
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
      {license.licensedEdition && (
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

function EditionGuide({ onDismiss }: { onDismiss: () => void }) {
  const t = useText();
  return (
    <IdentityDialog title={t("比较版本", "Compare editions")} onDismiss={onDismiss}>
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
    </IdentityDialog>
  );
}

export default function SiteLicense({ session }: { session: Session }) {
  const t = useText();
  const heading = useId();
  const [showGuide, setShowGuide] = useState(false);
  const owner = session.role === "owner";
  const queryKey = [licensePath, session.username, session.role];
  const view = useQuery({
    queryKey,
    queryFn: ({ signal }) => api<License>(licensePath, { signal, cache: "no-store" }),
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
  const license = view.data;

  async function installed(updated: License) {
    if (!isActiveOwner(session.username)) return;
    await client.cancelQueries({ queryKey, exact: true });
    if (isActiveOwner(session.username)) client.setQueryData(queryKey, updated);
  }

  return (
    <section className="site-license" aria-labelledby={heading}>
      <header className="site-license-header">
        <h2 id={heading}>{t("站点授权", "Site license")}</h2>
        <div className="site-license-header-actions">
          {license && <span className="site-license-status" data-status={license.status}>{t(...statuses[license.status])}</span>}
          <Button
            className="icon-btn"
            type="button"
            aria-label={t("比较版本", "Compare editions")}
            aria-haspopup="dialog"
            onPress={() => setShowGuide(true)}
          >
            <Info size={18} aria-hidden="true" />
          </Button>
        </div>
      </header>
      {view.isPending && <Waiting>{t("正在读取授权…", "Loading license details…")}</Waiting>}
      {view.isError && (
        <Problem retry={view.refetch}>{t("无法读取最新授权信息。", "Could not load the latest license details.")}</Problem>
      )}
      {license && (
        <>
          <p className="site-license-edition">{t(...editions[license.edition])}</p>
          <LicenseFacts license={license} owner={owner} />
          {owner && license.canInstall && <LicenseImport username={session.username} onInstalled={installed} />}
        </>
      )}
      {showGuide && <EditionGuide onDismiss={() => setShowGuide(false)} />}
    </section>
  );
}
