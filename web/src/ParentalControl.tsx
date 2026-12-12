import { useEffect, useRef, useState } from "react";
import { TabPanel } from "react-aria-components";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, CalendarDays, Pencil, Plus, Settings2, Trash2, UserRound, UsersRound } from "lucide-react";
import { Link, useSearchParams } from "react-router-dom";
import { api, client, message, query, type Session } from "./api";
import { AddChildDialog, EditChildDialog, type Child, type ChildPatch, type NewChild } from "./ChildSettingsEditor";
import IdentityDialog from "./IdentityDialog";
import PluginPage from "./PluginPage";
import { TimePolicies, TimePolicyDialog, TimePolicyOverview, type EditPolicy, type PolicyFields, type TimePolicy } from "./ParentalTimePolicies";
import SettingsTabs from "./SettingsTabs";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { parentalLogin, sessionKey } from "./sessionScope";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Empty, Problem } from "./ui";
import "./parental-control.css";

type Edit = { type: "add" } | { type: "edit"; child: Child } | { type: "delete"; child: Child } | EditPolicy;
type Family = {
  children: (Child & { exhaustionAction?: "logout" | "rest" })[];
  timePolicies: TimePolicy[];
  exhaustionActionSupported?: boolean;
};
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
  const [params, setParams] = useSearchParams();
  const tab = params.get("tab");
  const selected = tab === "schedule" || tab === "policies" ? tab : "children";
  function select(id: string) {
    const next = new URLSearchParams(params);
    if (id === "children") next.delete("tab");
    else next.set("tab", id);
    setParams(next);
  }
  const [edit, setEdit] = useState<Edit>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [feedback, setFeedback] = useState("");
  const submitting = useRef(false);
  function change(next?: Edit) { setEdit(next); setError(""); setFeedback(""); }
  async function write(fields?: ChildPatch | NewChild | PolicyFields) {
    if (!enabled || !edit || submitting.current) return false;
    const method = edit.type === "add" || edit.type === "policy-add" ? "POST"
      : edit.type === "edit" ? "PATCH" : edit.type === "policy-edit" ? "PUT" : "DELETE";
    const path = "child" in edit ? `${endpoint}/${encodeURIComponent(edit.child.username)}`
      : "policy" in edit ? `${policiesEndpoint}/${encodeURIComponent(edit.policy.id)}`
        : edit.type === "add" ? endpoint : policiesEndpoint;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await api<void>(query(path, { expectedUser: user }), {
        method,
        body: fields ? JSON.stringify(fields) : undefined,
      });
      const current = client.getQueryData<Session>(sessionKey);
      if (current?.username === user && current.role === "owner") {
        await client.invalidateQueries({ queryKey: key(user), exact: true });
        void client.invalidateQueries({ queryKey: [parentalLogin], exact: true });
        if (edit.type === "edit") return true;
        setEdit(undefined);
        setFeedback(edit.type === "delete" ? t("已删除儿童账号。", "Child account deleted.")
          : edit.type === "policy-delete" ? t("已删除时间策略。", "Time policy deleted.")
            : edit.type === "add" ? t("已保存儿童账号。", "Child account saved.")
              : t("已保存时间策略。", "Time policy saved."));
      }
    } catch (error) {
      if (edit.type === "edit") throw error;
      setError(message(error));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
    return false;
  }
  const family = children.data;
  const plugin = list.data?.plugins.find(item => item.id === "parental-control");
  if (plugin?.page && enabled && family && !list.isError && !children.isError) {
    return <PluginPage plugin={plugin} user={user} title={t("家长控制", "Parental controls")}
      state={{ family, tab: selected }} onCall={async (method, params) => {
        if (method === "family.tab" && (params === "children" || params === "policies" || params === "schedule"))
          return select(params);
        if (!params || typeof params !== "object") throw new Error("Missing family action");
        const id = "id" in params && typeof params.id === "string" ? params.id : "";
        const fields = "fields" in params ? params.fields : undefined;
        if (fields && typeof fields === "object" && "exhaustionAction" in fields) {
          const timeEdit = method === "child.edit" && "section" in fields && fields.section === "time";
          if (!family.exhaustionActionSupported || (method !== "child.add" && !timeEdit) ||
              (fields.exhaustionAction !== "rest" && fields.exhaustionAction !== "logout"))
            throw new Error(t("不支持此额度用完后的操作。", "Unsupported daily limit action."));
        }
        const safeId = id && !/[\/\\]/.test(id) && id !== "." && id !== "..";
        const child = safeId && family.children.some(item => item.username === id);
        const policy = safeId && family.timePolicies.some(item => item.id === id);
        const action = method === "child.add" ? [endpoint, "POST"]
          : method === "policy.add" ? [policiesEndpoint, "POST"]
          : child && method === "child.edit" ? [`${endpoint}/${encodeURIComponent(id)}`, "PATCH"]
          : child && method === "child.delete" ? [`${endpoint}/${encodeURIComponent(id)}`, "DELETE"]
          : policy && method === "policy.edit" ? [`${policiesEndpoint}/${encodeURIComponent(id)}`, "PUT"]
          : policy && method === "policy.delete" ? [`${policiesEndpoint}/${encodeURIComponent(id)}`, "DELETE"] : undefined;
        if (!action) throw new Error("Unsupported family action");
        await api<void>(query(action[0], { expectedUser: user }), {
          method: action[1], body: action[1] === "DELETE" ? undefined : JSON.stringify(fields),
        });
        const current = client.getQueryData<Session>(sessionKey);
        if (current?.username === user && current.role === "owner") {
          await client.invalidateQueries({ queryKey: key(user), exact: true });
          void client.invalidateQueries({ queryKey: [parentalLogin], exact: true });
        }
      }} />;
  }
  return (
    <div className="parental-page">
      <header className="page-intro">
        <h1>{t("家长控制", "Parental controls")}</h1>
      </header>
      {feedback && <p role="status">{feedback}</p>}
      {list.isError ? <Problem retry={() => void list.refetch()}>{message(list.error)}</Problem>
        : list.isPending || (enabled && children.isPending) ? (
          <ListSkeleton count={2} label={t("正在读取儿童账号…", "Loading child accounts…")} />
        ) : !enabled ? (
          <Empty figure="access" title={t("家长控制已关闭", "Parental controls are off")}
            action={<Link className="text-action" to="/plugins"><ArrowLeft size={17} aria-hidden />{t("前往插件管理", "Manage plugins")}</Link>} />
        ) : children.isError ? <Problem retry={() => void children.refetch()}>{message(children.error)}</Problem> : family && (
          <SettingsTabs compact keyboardActivation="manual" label={t("家长控制设置", "Parental control settings")} selectedKey={selected}
            onSelectionChange={(id) => select(String(id))} items={[
              { id: "children", label: t("儿童账号", "Child accounts"), icon: UsersRound },
              { id: "schedule", label: t("时间表", "Schedule"), icon: CalendarDays },
              { id: "policies", label: t("管理策略", "Manage policies"), icon: Settings2 },
            ]}>
            <TabPanel id="children">
              <section className="parental-section" aria-labelledby="parental-family-heading">
                <div className="parental-section-head">
                  <h2 id="parental-family-heading">{t("儿童账号", "Child accounts")}</h2>
                  <Button className="primary" onPress={() => change({ type: "add" })}><Plus size={17} aria-hidden />{t("添加儿童账号", "Add child account")}</Button>
                </div>
                {family.children.length ? <ul className="parental-children" role="list">
                  {family.children.map((child) => <ChildRow key={child.username} child={child} policy={family.timePolicies.find(({ id }) => id === child.viewing.timePolicyId)} edit={change} />)}
                </ul> : <p className="parental-empty">{t("还没有儿童账号", "No child accounts yet")}</p>}
              </section>
            </TabPanel>
            <TabPanel id="schedule" shouldForceMount><TimePolicyOverview policies={family.timePolicies} manage={() => select("policies")} /></TabPanel>
            <TabPanel id="policies"><TimePolicies policies={family.timePolicies} assignments={family.children.map((child) => child.viewing.timePolicyId)} edit={change} /></TabPanel>
          </SettingsTabs>
        )}
      {enabled && (edit?.type === "delete" ? <DeleteChild child={edit.child} busy={busy} error={error} dismiss={() => change()} confirm={() => void write()} />
        : edit?.type === "add" ? <AddChildDialog policies={family?.timePolicies ?? []} busy={busy} error={error} dismiss={() => change()} save={(fields) => void write(fields)} />
        : edit?.type === "edit" ? <EditChildDialog key={edit.child.username} child={edit.child} policies={family?.timePolicies ?? []} busy={busy} dismiss={() => change()} save={write} />
        : edit && <TimePolicyDialog edit={edit} busy={busy} error={error} dismiss={() => change()} save={(fields) => void write(fields)} />)}
    </div>
  );
}
