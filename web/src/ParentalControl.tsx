import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Pencil, Plus, Trash2, UserRound } from "lucide-react";
import { Link } from "react-router-dom";
import { api, client, message, query, type Session } from "./api";
import IdentityDialog from "./IdentityDialog";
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
  blockedKeywords: string[];
  remainingSeconds: number;
};
type Edit = { type: "add" } | { type: "edit" | "delete"; child: Child };
type ChildSettings = Pick<Child, "displayName" | "dailyMinutes" | "blockedKeywords"> & { password?: string };
const endpoint = "/api/parental-control/children";
const key = (user: string) => [endpoint, user] as const;

function duration(seconds: number, t: ReturnType<typeof useText>) {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (!minutes && rest) return t(`${rest} 秒`, `${rest} sec`);
  return rest ? t(`${minutes} 分 ${rest} 秒`, `${minutes} min ${rest} sec`) : t(`${minutes} 分钟`, `${minutes} min`);
}

function ChildRow({ child, edit }: { child: Child; edit: (edit: Edit) => void }) {
  const t = useText();
  const allowance = child.dailyMinutes * 60;
  const remaining = Math.max(0, Math.min(allowance, child.remainingSeconds));
  const used = allowance - remaining;
  return (
    <li className="parental-child">
      <div className="parental-child-name">
        <span className="parental-avatar"><UserRound size={22} aria-hidden /></span>
        <div><h2 dir="auto">{child.displayName}</h2><small dir="auto">@{child.username}</small></div>
      </div>
      <div className="parental-usage">
        <progress max={allowance || 1} value={used} aria-label={t(`${child.displayName} 今日已用时间`, `${child.displayName}’s time used today`)} />
        <p>{t(`已用 ${duration(used, t)}`, `${duration(used, t)} used`)}<span>{t(`剩余 ${duration(remaining, t)}`, `${duration(remaining, t)} left`)}</span></p>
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

function ChildEditor({ child, busy, error, dismiss, save }: {
  child?: Child;
  busy: boolean;
  error: string;
  dismiss: () => void;
  save: (fields: ChildSettings, username?: string) => void;
}) {
  const t = useText();
  const keywordsHelp = useId();
  const secretHelp = useId();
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
    const blockedKeywords = Array.from(new Set(String(data.get("blockedKeywords") ?? "").split(/\r?\n/u).map((word) => word.trim()).filter(Boolean)));
    const secret = String(data.get("password") ?? "");
    save({ displayName, blockedKeywords, dailyMinutes: Number(data.get("dailyMinutes")), ...(secret ? { password: secret } : {}) },
      child ? undefined : String(data.get("username") ?? "").trim());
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
          <label>{t("每日观看时长（分钟）", "Daily viewing limit (minutes)")}
            <input name="dailyMinutes" type="number" min={0} max={1440} step={1} inputMode="numeric" defaultValue={child?.dailyMinutes ?? 60} required />
          </label>
          <label>{t("屏蔽关键词", "Blocked keywords")}
            <textarea name="blockedKeywords" rows={3} defaultValue={child?.blockedKeywords.join("\n")} aria-describedby={keywordsHelp} />
          </label>
          <small id={keywordsHelp}>{t("每行输入一个关键词。", "Enter one keyword per line.")}</small>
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
    queryFn: ({ signal }) => api<{ children: Child[] }>(query(endpoint, { expectedUser: user }), { cache: "no-store", signal }),
    enabled,
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: true,
  });
  const [edit, setEdit] = useState<Edit>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [feedback, setFeedback] = useState<"saved" | "deleted">();
  const submitting = useRef(false);
  function change(next?: Edit) { setEdit(next); setError(""); setFeedback(undefined); }
  async function write(fields?: ChildSettings, username?: string) {
    if (!enabled || !edit || submitting.current) return;
    const method = edit.type === "add" ? "POST" : edit.type === "edit" ? "PUT" : "DELETE";
    const path = edit.type === "add" ? endpoint : `${endpoint}/${encodeURIComponent(edit.child.username)}`;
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
        if (edit.type === "delete") client.setQueryData<{ children: Child[] }>(key(user), (old) => old && ({
          children: old.children.filter(({ username }) => username !== edit.child.username),
        }));
        void client.invalidateQueries({ queryKey: key(user), exact: true });
        void client.invalidateQueries({ queryKey: [parentalLogin], exact: true });
        setEdit(undefined);
        setFeedback(edit.type === "delete" ? "deleted" : "saved");
      }
    } catch (error) {
      setError(message(error));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }
  return (
    <div className="parental-page">
      <header className="page-intro">
        <div><h1>{t("家长控制", "Parental controls")}</h1>
          <p>{t("管理儿童账号、每日观看时长和屏蔽关键词。", "Manage child accounts, daily viewing limits and blocked keywords.")}</p>
        </div>
        {enabled && children.isSuccess && <Button className="primary" onPress={() => change({ type: "add" })}><Plus size={19} aria-hidden />{t("添加儿童账号", "Add child account")}</Button>}
      </header>
      {feedback && <p role="status">{feedback === "deleted" ? t("已删除儿童账号。", "Child account deleted.") : t("已保存儿童账号。", "Child account saved.")}</p>}
      {list.isError ? <Problem retry={() => void list.refetch()}>{message(list.error)}</Problem>
        : list.isPending || (enabled && children.isPending) ? (
          <ListSkeleton count={2} label={t("正在读取儿童账号…", "Loading child accounts…")} />
        ) : !enabled ? (
          <Empty title={t("家长控制已关闭", "Parental controls are off")}
            action={<Link className="text-action" to="/plugins"><ArrowLeft size={17} aria-hidden />{t("前往插件管理", "Manage plugins")}</Link>} />
        ) : children.isError ? <Problem retry={() => void children.refetch()}>{message(children.error)}</Problem>
          : children.data?.children.length ? (
            <ul className="parental-children" role="list">{children.data.children.map((child) => <ChildRow key={child.username} child={child} edit={change} />)}</ul>
          ) : <Empty title={t("还没有儿童账号", "No child accounts yet")} />}
      {enabled && (edit?.type === "delete" ? <DeleteChild child={edit.child} busy={busy} error={error} dismiss={() => change()} confirm={() => void write()} />
        : edit && <ChildEditor child={edit.type === "edit" ? edit.child : undefined} busy={busy} error={error} dismiss={() => change()} save={(fields, username) => void write(fields, username)} />)}
    </div>
  );
}
