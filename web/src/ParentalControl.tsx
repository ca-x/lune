import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Pencil, Plus, Trash2, UserRound } from "lucide-react";
import { Link } from "react-router-dom";
import { api, client, message, query, type Session } from "./api";
import { mediaLabels, mediaTypes, type MediaType } from "./childContent";
import IdentityDialog from "./IdentityDialog";
import { TimePolicies, TimePolicyDialog, type EditPolicy, type PolicyFields, type TimePolicy } from "./ParentalTimePolicies";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { parentalLogin, sessionKey } from "./sessionScope";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Empty, Problem } from "./ui";
import "./parental-control.css";

type Child = {
  username: string;
  displayName: string;
  dailyMinutes: number;
  legacyDailyMinutes: number;
  blockedKeywords: string[];
  viewing: { timePolicyId: string | null; allowedTypes: MediaType[]; suggestedKeywords: string[] };
  usedSeconds: number;
  remainingSeconds: number;
};
type Edit = { type: "add" } | { type: "edit"; child: Child } | { type: "delete"; child: Child } | EditPolicy;
type ChildSettings = Pick<Child, "displayName" | "blockedKeywords" | "viewing"> & { password?: string };
type Family = { children: Child[]; timePolicies: TimePolicy[] };
const endpoint = "/api/parental-control/children";
const policiesEndpoint = "/api/parental-control/time-policies";
const key = (user: string) => [endpoint, user] as const;

function duration(seconds: number, t: ReturnType<typeof useText>) {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (!minutes && rest) return t(`${rest} 秒`, `${rest} sec`);
  return rest ? t(`${minutes} 分 ${rest} 秒`, `${minutes} min ${rest} sec`) : t(`${minutes} 分钟`, `${minutes} min`);
}

function ChildRow({ child, policy, edit }: { child: Child; policy?: TimePolicy; edit: (edit: Edit) => void }) {
  const t = useText();
  const allowance = child.dailyMinutes * 60;
  return (
    <li className="parental-child">
      <div className="parental-child-name">
        <span className="parental-avatar"><UserRound size={22} aria-hidden /></span>
        <div><h3 dir="auto">{child.displayName}</h3><small dir="auto">@{child.username}</small></div>
      </div>
      <div className="parental-usage">
        <small dir="auto">{policy?.name ?? t(`每天 ${child.legacyDailyMinutes} 分钟`, `${child.legacyDailyMinutes} min every day`)}</small>
        <progress max={allowance || 1} value={Math.min(child.usedSeconds, allowance)} aria-label={t(`${child.displayName} 今日已用时间`, `${child.displayName}’s time used today`)} />
        <p>{t(`已用 ${duration(child.usedSeconds, t)}`, `${duration(child.usedSeconds, t)} used`)}<span>{t(`剩余 ${duration(child.remainingSeconds, t)}`, `${duration(child.remainingSeconds, t)} left`)}</span></p>
      </div>
      <div className="parental-actions">
        <Button className="secondary" aria-label={t(`编辑 ${child.displayName}`, `Edit ${child.displayName}`)} onPress={() => edit({ type: "edit", child })}>
          <Pencil size={16} aria-hidden />{t("编辑", "Edit")}
        </Button>
        <Button className="secondary" aria-label={t(`删除 ${child.displayName}`, `Delete ${child.displayName}`)} onPress={() => edit({ type: "delete", child })}>
          <Trash2 size={16} aria-hidden />{t("删除", "Delete")}
        </Button>
      </div>
    </li>
  );
}

function DeleteChild({ child, busy, error, dismiss, confirm }: { child: Child; busy: boolean; error: string; dismiss: () => void; confirm: () => void }) {
  const t = useText();
  const safeAction = useRef<HTMLButtonElement>(null);
  useEffect(() => safeAction.current?.focus(), []);
  return (
    <IdentityDialog title={t(`删除 ${child.displayName} 的账号？`, `Delete ${child.displayName}’s account?`)} busy={busy} onDismiss={dismiss}>
      <p>{t("删除后，孩子将退出登录并失去此账号的访问权限。", "Deleting this account signs the child out and removes their access.")}</p>
      {error && <Problem>{error}</Problem>}
      <footer>
        <button ref={safeAction} className="secondary" type="button" disabled={busy} onClick={dismiss}>{t("取消", "Cancel")}</button>
        <Button className="identity-danger" disabled={busy} onPress={confirm}>{busy ? t("正在删除…", "Deleting…") : t("删除账号", "Delete account")}</Button>
      </footer>
    </IdentityDialog>
  );
}

function ChildEditor({ child, policies, busy, error, dismiss, save }: {
  child?: Child;
  policies: TimePolicy[];
  busy: boolean;
  error: string;
  dismiss: () => void;
  save: (fields: ChildSettings, username?: string) => void;
}) {
  const t = useText();
  const blockedHelp = useId();
  const suggestedHelp = useId();
  const secretHelp = useId();
  const scheduleId = useId();
  const scheduleHelp = useId();
  const [timePolicyId, setTimePolicyId] = useState(child?.viewing.timePolicyId ?? "");
  const policy = policies.find(({ id }) => id === timePolicyId);
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const name = form.elements.namedItem("displayName") as HTMLInputElement;
    const displayName = name.value.trim();
    if (!displayName) {
      name.setCustomValidity(t("请输入昵称。", "Enter a display name."));
      name.reportValidity();
      return;
    }
    const words = (field: string) => Array.from(new Set(String(data.get(field) ?? "").split(/\r?\n/u).map((word) => word.trim()).filter(Boolean)));
    const allowedTypes = data.getAll("allowedTypes") as MediaType[];
    const secret = String(data.get("password") ?? "");
    save({
      displayName,
      blockedKeywords: words("blockedKeywords"),
      viewing: { timePolicyId: timePolicyId || null, allowedTypes, suggestedKeywords: words("suggestedKeywords") },
      ...(secret ? { password: secret } : {}),
    }, child ? undefined : String(data.get("username") ?? "").trim());
  }
  return (
    <IdentityDialog title={child ? t("编辑儿童账号", "Edit child account") : t("添加儿童账号", "Add child account")} busy={busy} onDismiss={dismiss}>
      <form className="parental-form" method="post" onSubmit={submit}>
        <fieldset disabled={busy}>
          <legend className="sr-only">{t("儿童账号资料", "Child account details")}</legend>
          {!child && <label>{t("用户名", "Username")}
            <input name="username" autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} required />
          </label>}
          <label>{t("昵称", "Display name")}
            <input name="displayName" defaultValue={child?.displayName} required onInput={(event) => event.currentTarget.setCustomValidity("")} />
          </label>
          <label>{child ? t("新密码（可选）", "New password (optional)") : t("密码", "Password")}
            <input name="password" type="password" autoComplete="new-password" required={!child} aria-describedby={child ? secretHelp : undefined} />
          </label>
          {child && <small id={secretHelp}>{t("设置新密码后，孩子需要重新登录。", "Setting a new password signs the child out.")}</small>}
          <div className="parental-field">
            <label htmlFor={scheduleId}>{t("时间策略", "Time policy")}</label>
            <select id={scheduleId} name="timePolicyId" value={timePolicyId} onChange={(event) => setTimePolicyId(event.target.value)} aria-describedby={scheduleHelp}>
              <option value="">{t(`每天 ${child?.legacyDailyMinutes ?? 60} 分钟`, `${child?.legacyDailyMinutes ?? 60} min every day`)}</option>
              {policies.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
            </select>
          </div>
          <small id={scheduleHelp}>{policy
            ? t(`周一至周五每天 ${policy.weekdayMinutes} 分钟，周六和周日每天 ${policy.weekendMinutes} 分钟。`, `Mon–Fri ${policy.weekdayMinutes} min per day · Sat–Sun ${policy.weekendMinutes} min per day`)
            : t("可在时间策略列表里添加周内和周末额度。", "Add a time policy to set separate weekday and weekend limits.")}</small>
          <fieldset className="parental-types">
            <legend>{t("允许观看的类型", "Allowed video types")}</legend>
            <div>{mediaTypes.map((type) => (
              <label key={type}>
                <input type="checkbox" name="allowedTypes" value={type} defaultChecked={child ? child.viewing.allowedTypes.includes(type) : type === "movie"} />
                {t(...mediaLabels[type])}
              </label>
            ))}</div>
          </fieldset>
          <div className="parental-keywords">
            <label>{t("推荐关键词", "Suggested searches")}
              <textarea name="suggestedKeywords" rows={3} defaultValue={child?.viewing.suggestedKeywords.join("\n")} aria-describedby={suggestedHelp} />
              <small id={suggestedHelp}>{t("每行一个。孩子可在片库点选搜索。", "One per line. This child can tap a suggestion to search.")}</small>
            </label>
            <label>{t("屏蔽关键词", "Blocked keywords")}
              <textarea name="blockedKeywords" rows={3} defaultValue={child?.blockedKeywords.join("\n")} aria-describedby={blockedHelp} />
              <small id={blockedHelp}>{t("每行一个。用于屏蔽搜索和推荐。", "One per line. These words are blocked in searches and suggestions.")}</small>
            </label>
          </div>
        </fieldset>
        {error && <Problem>{error}</Problem>}
        <footer>
          <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
          <Button className="primary" type="submit" disabled={busy}>{busy ? t("正在保存…", "Saving…") : t("保存", "Save")}</Button>
        </footer>
      </form>
    </IdentityDialog>
  );
}

export default function ParentalControl() {
  const t = useText();
  const { permissions, list, user } = usePlugins();
  const enabled = permissions?.enabled.has("parental-control") === true;
  const children = useQuery({
    queryKey: key(user),
    queryFn: ({ signal }) => api<Family>(query(endpoint, { expectedUser: user }), { cache: "no-store", signal }),
    enabled,
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: true,
  });
  const [edit, setEdit] = useState<Edit>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [feedback, setFeedback] = useState("");
  const submitting = useRef(false);
  function change(next?: Edit) { setEdit(next); setError(""); setFeedback(""); }
  async function write(fields?: ChildSettings | PolicyFields, username?: string) {
    if (!enabled || !edit || submitting.current) return;
    const method = edit.type === "add" || edit.type === "policy-add" ? "POST"
      : edit.type === "edit" || edit.type === "policy-edit" ? "PUT" : "DELETE";
    const path = "child" in edit ? `${endpoint}/${encodeURIComponent(edit.child.username)}`
      : "policy" in edit ? `${policiesEndpoint}/${encodeURIComponent(edit.policy.id)}`
        : edit.type === "add" ? endpoint : policiesEndpoint;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await api<void>(query(path, { expectedUser: user }), {
        method,
        body: fields ? JSON.stringify(edit.type === "add" ? { ...fields, username } : fields) : undefined,
      });
      const current = client.getQueryData<Session>(sessionKey);
      if (current?.username === user && current.role === "owner") {
        await client.invalidateQueries({ queryKey: key(user), exact: true });
        void client.invalidateQueries({ queryKey: [parentalLogin], exact: true });
        setEdit(undefined);
        setFeedback(edit.type === "delete" ? t("已删除儿童账号。", "Child account deleted.")
          : edit.type === "policy-delete" ? t("已删除时间策略。", "Time policy deleted.")
            : edit.type === "add" || edit.type === "edit" ? t("已保存儿童账号。", "Child account saved.")
              : t("已保存时间策略。", "Time policy saved."));
      }
    } catch (error) {
      setError(message(error));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }
  const family = children.data;
  return (
    <div className="parental-page">
      <header className="page-intro">
        <div><h1>{t("家长控制", "Parental controls")}</h1>
          <p>{t("为每个孩子选择观看类型、时间策略和推荐搜索词。", "Choose video types, a time policy and suggested searches for each child.")}</p>
        </div>
        {enabled && children.isSuccess && <Button className="primary" onPress={() => change({ type: "add" })}><Plus size={19} aria-hidden />{t("添加儿童账号", "Add child account")}</Button>}
      </header>
      {feedback && <p role="status">{feedback}</p>}
      {list.isError ? <Problem retry={() => void list.refetch()}>{message(list.error)}</Problem>
        : list.isPending || (enabled && children.isPending) ? (
          <ListSkeleton count={2} label={t("正在读取儿童账号…", "Loading child accounts…")} />
        ) : !enabled ? (
          <Empty title={t("家长控制已关闭", "Parental controls are off")}
            action={<Link className="text-action" to="/plugins"><ArrowLeft size={17} aria-hidden />{t("前往插件管理", "Manage plugins")}</Link>} />
        ) : children.isError ? <Problem retry={() => void children.refetch()}>{message(children.error)}</Problem> : family && (
          <>
            <section className="parental-section" aria-labelledby="parental-family-heading">
              <h2 id="parental-family-heading">{t("儿童账号", "Child accounts")}</h2>
              {family.children.length ? (
                <ul className="parental-children" role="list">
                  {family.children.map((child) => <ChildRow key={child.username} child={child} policy={family.timePolicies.find(({ id }) => id === child.viewing.timePolicyId)} edit={change} />)}
                </ul>
              ) : <p className="parental-empty">{t("还没有儿童账号", "No child accounts yet")}</p>}
            </section>
            <TimePolicies policies={family.timePolicies} assignments={family.children.map((child) => child.viewing.timePolicyId)} edit={change} />
          </>
        )}
      {enabled && (edit?.type === "delete" ? <DeleteChild child={edit.child} busy={busy} error={error} dismiss={() => change()} confirm={() => void write()} />
        : edit?.type === "add" || edit?.type === "edit"
          ? <ChildEditor child={edit.type === "edit" ? edit.child : undefined} policies={family?.timePolicies ?? []} busy={busy} error={error} dismiss={() => change()} save={(fields, username) => void write(fields, username)} />
          : edit && <TimePolicyDialog edit={edit} busy={busy} error={error} dismiss={() => change()} save={(fields) => void write(fields)} />)}
    </div>
  );
}
