import { useQuery } from "@tanstack/react-query";
import { Plus, RefreshCw } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { Switch } from "react-aria-components";
import { ApiError, api, client, message, query, useApi, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { refreshPluginCatalog, usePlugins } from "./plugins";
import { useLang, useText } from "./preferences";
import { Button, Problem, TextInput } from "./ui";
import "./personal-subscriptions.css";
import "./plugins.css";

const endpoint = "/api/account/subscriptions";
const adminEndpoint = "/api/admin/personal-subscriptions";

type Subscription = {
  id: string;
  name: string;
  host: string;
  sourceCount: number;
  refreshedAt: string;
};
type List = {
  availability: "enabled" | "licenseRequired" | "siteDisabled" | "sourceRestricted";
  subscriptions: Subscription[];
  limit: number;
};
type Settings = { eligible: boolean; enabled: boolean };
type Action = { kind: "add" } | { kind: "refresh" | "remove"; entry: Subscription };

function SubscriptionForm({ busy, issue, onCancel, onSubmit }: {
  busy: boolean;
  issue?: unknown;
  onCancel: () => void;
  onSubmit: (form: FormData) => void;
}) {
  const t = useText();
  const details = useId();
  const errorId = useId();
  const nameId = useId();
  const addressId = useId();
  const input = useRef<HTMLInputElement>(null);
  const [invalid, setInvalid] = useState(false);
  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    if (issue && !busy) input.current?.focus();
  }, [issue, busy]);
  return (
    <IdentityDialog title={t("添加个人订阅", "Add personal subscription")} busy={busy} onDismiss={onCancel}>
      <form method="post" action={endpoint} onSubmit={(event) => {
        event.preventDefault();
        onSubmit(new FormData(event.currentTarget));
      }}>
        <div className="personal-subscription-field">
          <label htmlFor={addressId}>{t("订阅地址", "Subscription URL")}</label>
          <TextInput id={addressId} ref={input} name="url" type="url" required maxLength={4096}
            readOnly={busy} spellCheck={false} autoCapitalize="none" placeholder="https://"
            aria-invalid={invalid || !!issue} aria-describedby={issue ? `${details} ${errorId}` : details}
            onInvalid={() => setInvalid(true)} onChange={() => setInvalid(false)} />
          <small id={details}>{t("支持可公开访问的 CMS 视频订阅。", "Use an HTTP or HTTPS subscription with public CMS sources.")}</small>
          {!!issue && <div id={errorId}><Problem>{message(issue)}</Problem></div>}
        </div>
        <div className="personal-subscription-field">
          <label htmlFor={nameId}>{t("显示名称（选填）", "Display name (optional)")}</label>
          <TextInput id={nameId} name="name" maxLength={160} readOnly={busy} />
        </div>
        <footer>
          <Button className="secondary" type="button" disabled={busy} onPress={onCancel}>{t("取消", "Cancel")}</Button>
          <Button className="primary" type="submit" disabled={busy}>{busy ? t("正在导入…", "Importing…") : t("导入订阅", "Import subscription")}</Button>
        </footer>
      </form>
    </IdentityDialog>
  );
}

export default function PersonalSubscriptions() {
  const t = useText();
  const lang = useLang();
  const { user } = usePlugins();
  const heading = useId();
  const path = query(endpoint, { expectedUser: user });
  const list = useQuery({
    queryKey: [endpoint, user],
    queryFn: ({ signal }) => api<List>(path, { signal, cache: "no-store" }),
    enabled: !!user,
    refetchOnWindowFocus: "always",
  });
  const headingRef = useRef<HTMLHeadingElement>(null);
  const running = useRef(false);
  const [dialog, setDialog] = useState<Action>();
  const [pending, setPending] = useState<Action>();
  const [feedback, setFeedback] = useState("");
  const [issue, setIssue] = useState<{ action: Action; error: unknown }>();
  const data = list.data;
  if (!data || (data.availability !== "enabled" && !data.subscriptions.length)) return null;
  const allowed = data.availability === "enabled";
  const atLimit = data.subscriptions.length >= data.limit;
  const date = new Intl.DateTimeFormat(lang, { dateStyle: "medium", timeStyle: "short" });

  function closeDialog() {
    setDialog(undefined);
    setIssue(undefined);
  }

  async function apply(action: Action, form?: FormData) {
    if (running.current) return;
    running.current = true;
    setPending(action);
    setIssue(undefined);
    setFeedback("");
    try {
      if (action.kind === "add") {
        const row = await api<Subscription>(path, { method: "POST", body: JSON.stringify({
          url: form?.get("url"), name: form?.get("name"),
        }) });
        client.setQueryData<List>([endpoint, user], previous => previous && ({ ...previous, subscriptions: [...previous.subscriptions, row] }));
        setFeedback(t(`已导入 ${row.sourceCount} 个片源。`, `Imported ${row.sourceCount} ${row.sourceCount === 1 ? "source" : "sources"}.`));
      } else {
        const route = `${endpoint}/${encodeURIComponent(action.entry.id)}`;
        if (action.kind === "refresh") {
          const row = await api<Subscription>(query(`${route}/refresh`, { expectedUser: user }), { method: "POST" });
          client.setQueryData<List>([endpoint, user], previous => previous && ({ ...previous, subscriptions: previous.subscriptions.map(entry => entry.id === row.id ? row : entry) }));
          setFeedback(t("订阅已更新。", "Subscription refreshed."));
        } else {
          await api(query(route, { expectedUser: user }), { method: "DELETE" });
          client.setQueryData<List>([endpoint, user], previous => previous && ({ ...previous, subscriptions: previous.subscriptions.filter(entry => entry.id !== action.entry.id) }));
          setFeedback(t("订阅已移除。", "Subscription removed."));
          requestAnimationFrame(() => headingRef.current?.focus());
        }
      }
      closeDialog();
      await Promise.all([refreshPluginCatalog(), list.refetch()]);
    } catch (error) {
      setIssue({ action, error });
      if (error instanceof ApiError && [403, 404, 409].includes(error.status)) void list.refetch();
    } finally {
      running.current = false;
      setPending(undefined);
    }
  }

  return (
    <section className="admin-section personal-subscriptions" aria-labelledby={heading}>
      <header className="personal-subscriptions-heading">
        <div>
          <h2 id={heading} ref={headingRef} tabIndex={-1}>{t("个人订阅", "Personal subscriptions")}</h2>
          {allowed && <p>{t("导入的片源仅出现在你的片库和搜索中。", "Imported sources appear in your library and search results.")}</p>}
        </div>
        {allowed && !atLimit && <Button type="button" className="primary" onPress={() => setDialog({ kind: "add" })} disabled={!!pending}>
          <Plus size={17} aria-hidden="true" /> {t("添加订阅", "Add subscription")}
        </Button>}
      </header>
      {allowed ? (atLimit && <p>{t(`已达到 ${data.limit} 个订阅的上限。`, `You have reached the limit of ${data.limit} subscriptions.`)}</p>) : (
        <p>{data.availability === "licenseRequired"
          ? t("需要旗舰版才能使用已保存的订阅。", "An Ultimate license is required to use your saved subscriptions.")
          : data.availability === "sourceRestricted"
            ? t("你的账号当前仅能访问站点为你指定的播放源。", "Your account is currently limited to its assigned playback sources.")
            : t("站长已停用个人订阅。你的订阅仍保存在此处。", "The site owner has turned off personal subscriptions. Your subscriptions are still saved here.")}</p>
      )}
      <div role="status" className="personal-subscriptions-status">{feedback}</div>
      {list.isError && <Problem retry={() => void list.refetch()}>{message(list.error)}</Problem>}
      {data.subscriptions.length > 0 && <ul className="personal-subscriptions-list">
        {data.subscriptions.map((entry) => (
          <li key={entry.id}>
            <div className="personal-subscription-row">
              <div>
                <h3 dir="auto">{entry.name}</h3>
                <p>
                  {entry.host !== entry.name && <><bdi>{entry.host}</bdi><span aria-hidden="true"> · </span></>}
                  {t(`${entry.sourceCount} 个片源`, `${entry.sourceCount} ${entry.sourceCount === 1 ? "source" : "sources"}`)}
                </p>
                <p>{t("上次更新", "Last updated")} <time dateTime={entry.refreshedAt}>{date.format(new Date(entry.refreshedAt))}</time></p>
              </div>
              <div className="personal-subscription-actions">
                {allowed && <Button type="button" className="secondary"
                  aria-disabled={!!pending} aria-busy={pending?.kind === "refresh" && pending.entry.id === entry.id}
                  aria-label={t(`刷新 ${entry.name}`, `Refresh ${entry.name}`)} onPress={() => void apply({ kind: "refresh", entry })}>
                  <RefreshCw size={16} aria-hidden="true" />
                  {pending?.kind === "refresh" && pending.entry.id === entry.id ? t("正在刷新…", "Refreshing…") : t("刷新", "Refresh")}
                </Button>}
                <Button type="button" className="secondary" disabled={!!pending} aria-label={t(`移除 ${entry.name}`, `Remove ${entry.name}`)}
                  onPress={() => { setIssue(undefined); setDialog({ kind: "remove", entry }); }}>{t("移除", "Remove")}</Button>
              </div>
            </div>
            {issue?.action.kind === "refresh" && issue.action.entry.id === entry.id && (
              <Problem><>{message(issue.error)} {t("已保留上次成功导入的片源。", "The last successful import is still saved.")}</></Problem>
            )}
          </li>
        ))}
      </ul>}
      {dialog?.kind === "add" && <SubscriptionForm busy={!!pending} issue={issue?.error}
        onCancel={closeDialog} onSubmit={(form) => void apply(dialog, form)} />}
      {dialog?.kind === "remove" && (
        <IdentityDialog title={t("移除订阅", "Remove subscription")} busy={!!pending} onDismiss={closeDialog}>
          <p>{t(`移除「${dialog.entry.name}」后，订阅中的片源将从你的片库移除。`, `The sources in “${dialog.entry.name}” will be removed from your library.`)}</p>
          {issue && <Problem>{message(issue.error)}</Problem>}
          <footer>
            <Button type="button" className="secondary" disabled={!!pending} onPress={closeDialog}>{t("取消", "Cancel")}</Button>
            <Button type="button" className="identity-danger" disabled={!!pending} onPress={() => void apply(dialog)}>{pending ? t("正在移除…", "Removing…") : t("移除订阅", "Remove subscription")}</Button>
          </footer>
        </IdentityDialog>
      )}
    </section>
  );
}

export function PersonalSubscriptionSettings() {
  const t = useText();
  const user = useApi<Session>("/api/session").data?.username;
  const path = query(adminEndpoint, { expectedUser: user });
  const settings = useApi<Settings>(path, !!user);
  const heading = useId();
  const instructions = useId();
  const [desired, setDesired] = useState<boolean>();
  const [busy, setBusy] = useState(false);
  const saving = useRef(false);
  const [feedback, setFeedback] = useState("");
  const [issue, setIssue] = useState<unknown>();
  const baseline = settings.data;
  const selected = desired ?? baseline?.enabled ?? false;

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving.current || !baseline || selected === baseline.enabled) return;
    saving.current = true;
    setBusy(true);
    setIssue(undefined);
    setFeedback("");
    try {
      const saved = await api<Settings>(path, { method: "PATCH", body: JSON.stringify({ enabled: selected, expected: baseline.enabled }) });
      client.setQueryData([path], saved);
      setDesired(undefined);
      setFeedback(t("已保存。", "Saved."));
      await Promise.all([
        refreshPluginCatalog(),
        client.invalidateQueries({ queryKey: [endpoint] }),
        client.invalidateQueries({ queryKey: ["/api/admin/config_file"] }),
      ]);
    } catch (error) {
      setIssue(error);
      void settings.refetch();
    } finally {
      saving.current = false;
      setBusy(false);
    }
  }

  return (
    <section className="identity-block personal-subscription-settings" aria-labelledby={heading}>
      <h2 id={heading}>{t("个人订阅", "Personal subscriptions")}</h2>
      {settings.isPending ? <ListSkeleton count={1} label={t("正在读取设置…", "Loading settings…")} /> : !baseline ? (
        <Problem retry={() => void settings.refetch()}>{message(settings.error)}</Problem>
      ) : (
        <form onSubmit={save} aria-labelledby={heading}>
          <Switch className="plugin-toggle" isSelected={selected} isReadOnly={busy}
            isDisabled={!baseline.eligible && !selected}
            aria-describedby={instructions} onChange={(value) => {
              setDesired(value);
              setFeedback("");
              setIssue(undefined);
            }}>
            <span className="plugin-label">{t("允许成员添加个人订阅", "Allow members to add personal subscriptions")}</span>
            <span className="plugin-switch" aria-hidden="true"><i /></span>
          </Switch>
          <p id={instructions}>{baseline.eligible
            ? t("普通成员可在「我的播放源」导入公开的 CMS 订阅。片源只对添加者可见。", "Members can import public CMS subscriptions in My playback sources. Only the account that added a subscription can use it.")
            : t("旗舰版可启用此设置。", "An Ultimate license is required to enable this setting.")}</p>
          <div className="personal-subscription-actions">
            <Button type="submit" className="secondary" disabled={busy || selected === baseline.enabled}>{busy ? t("正在保存…", "Saving…") : t("保存订阅设置", "Save subscription settings")}</Button>
            <span role="status">{feedback}</span>
          </div>
          {!!issue && <Problem>{message(issue)}</Problem>}
        </form>
      )}
    </section>
  );
}
