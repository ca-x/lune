import { QueryClient, useQuery } from "@tanstack/react-query";
import { useEffect, useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { useText } from "./preferences";
import "./identity.css";

const siteLicensePath = "/api/license/site";
// The startup check belongs to the hostname, so account changes do not reset it.
const siteLicenseClient = new QueryClient();

type SiteDomainStatus = {
  status: "ok" | "domainMismatch";
  currentDomain: string | null;
  domain: string | null;
};

export const includedLicenseDomains = [
  "本地地址、heiyu.space 及其子域名",
  "Local addresses, heiyu.space and its subdomains",
] as const;

export function refreshSiteLicenseGate() {
  return siteLicenseClient.invalidateQueries({ queryKey: [siteLicensePath] });
}

function licensedDomainUrl(domain: string | null) {
  const host = domain?.toLowerCase().replace(/\.$/, "");
  if (!host || !/^(?:[a-z0-9-]+(?:\.[a-z0-9-]+)*|\[[a-f0-9:.]+\])$/.test(host)) return;
  try {
    const url = new URL(`https://${host}`);
    if (url.hostname === host && host !== location.hostname.toLowerCase().replace(/\.$/, ""))
      return url.href;
  } catch {
    // A signed value that is not a browser hostname can still be shown as text.
  }
}

function DomainMismatch({ site }: { site: SiteDomainStatus }) {
  const t = useText();
  const title = useId();
  const description = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const href = licensedDomainUrl(site.domain);

  useLayoutEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    heading.current?.focus();
    return () => modal.close();
  }, []);

  return (
    <dialog
      ref={dialog}
      className="identity-dialog site-license-block"
      aria-labelledby={title}
      aria-describedby={description}
      closedby="none"
      onCancel={(event) => event.preventDefault()}
    >
      <h1 id={title} ref={heading} tabIndex={-1}>{t("授权域名不匹配", "License domain mismatch")}</h1>
      <p id={description}>{t("请通过授权地址打开本站。", "Open this site at an authorized address to continue.")}</p>
      <dl className="site-license-facts">
        <div>
          <dt>{t("当前域名", "Current domain")}</dt>
          <dd>{site.currentDomain || location.hostname}</dd>
        </div>
        {site.domain && (
          <div>
            <dt>{t("授权域名", "Licensed domain")}</dt>
            <dd>{site.domain}</dd>
          </div>
        )}
        <div className="site-license-wide">
          <dt>{t("始终允许", "Always allowed")}</dt>
          <dd>{t(...includedLicenseDomains)}</dd>
        </div>
      </dl>
      {href && (
        <footer>
          <a className="primary" href={href} referrerPolicy="no-referrer">
            {t("打开授权域名", "Open licensed domain")}
          </a>
        </footer>
      )}
    </dialog>
  );
}

export default function SiteLicenseGate({ children, fallback }: { children: ReactNode; fallback: ReactNode }) {
  const hostname = location.hostname;
  const check = useQuery({
    queryKey: [siteLicensePath, hostname],
    queryFn: async ({ signal }): Promise<SiteDomainStatus> => {
      const timeout = AbortSignal.timeout?.(5_000);
      const response = await fetch(`${siteLicensePath}?host=${encodeURIComponent(hostname)}`, {
        cache: "no-store",
        credentials: "omit",
        signal: (timeout && AbortSignal.any?.([signal, timeout])) || signal,
      });
      if (!response.ok) throw new Error(`Site license check failed (${response.status})`);
      return response.json();
    },
    networkMode: "always",
    retry: false,
    staleTime: 30_000,
  }, siteLicenseClient);
  useEffect(() => {
    siteLicenseClient.mount();
    return () => siteLicenseClient.unmount();
  }, []);

  if (check.data?.status === "domainMismatch") return <DomainMismatch site={check.data} />;
  if (!check.isFetched) return fallback;
  return children;
}
