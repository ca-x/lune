import { useId, useState, type FormEvent } from "react";
import { TabPanel } from "react-aria-components";
import { Clock3, Film, UserRound } from "lucide-react";
import { message } from "./api";
import { mediaLabels, mediaTypes, type MediaType } from "./childContent";
import IdentityDialog from "./IdentityDialog";
import { PolicyAllowance, type TimePolicy } from "./ParentalTimePolicies";
import { useText } from "./preferences";
import SettingsTabs from "./SettingsTabs";
import { Button, Problem } from "./ui";

type AccountFields = { displayName: string; password?: string };
type TimeFields = { timePolicyId: string | null };
type ContentFields = { blockedKeywords: string[]; allowedTypes: MediaType[]; suggestedKeywords: string[] };
export type ChildPatch = ({ section: "account" } & AccountFields) | ({ section: "time" } & TimeFields) | ({ section: "content" } & ContentFields);
export type NewChild = AccountFields & { username: string; blockedKeywords: string[]; viewing: TimeFields & Omit<ContentFields, "blockedKeywords"> };
export type Child = Omit<NewChild, "password"> & {
  dailyMinutes: number;
  legacyDailyMinutes: number;
  usedSeconds: number;
  remainingSeconds: number;
};

type EditorProps = { policies: TimePolicy[]; busy: boolean; dismiss: () => void };
type Section = ChildPatch["section"];
type T = ReturnType<typeof useText>;

function readAccount(form: HTMLFormElement, data: FormData, t: T): AccountFields | undefined {
  const name = form.elements.namedItem("displayName") as HTMLInputElement;
  const displayName = name.value.trim();
  if (!displayName) {
    name.setCustomValidity(t("请输入昵称。", "Enter a display name."));
    name.reportValidity();
    return;
  }
  const secret = String(data.get("password") ?? "");
  return { displayName, ...(secret ? { password: secret } : {}) };
}

function readTime(data: FormData): TimeFields {
  return { timePolicyId: String(data.get("timePolicyId") ?? "") || null };
}

function readContent(data: FormData): ContentFields {
  const words = (field: string) => Array.from(new Set(String(data.get(field) ?? "").split(/\r?\n/u).map((word) => word.trim()).filter(Boolean)));
  return {
    blockedKeywords: words("blockedKeywords"),
    allowedTypes: data.getAll("allowedTypes") as MediaType[],
    suggestedKeywords: words("suggestedKeywords"),
  };
}

function AccountInputs({ child }: { child?: Child }) {
  const t = useText();
  const secretHelp = useId();
  return <>
    {child ? <div className="parental-account-name"><span>{t("用户名", "Username")}</span><strong dir="auto">@{child.username}</strong></div>
      : <label>{t("用户名", "Username")}
        <input name="username" autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} required />
      </label>}
    <label>{t("昵称", "Display name")}
      <input name="displayName" defaultValue={child?.displayName} required onInput={(event) => event.currentTarget.setCustomValidity("")} />
    </label>
    <label>{child ? t("新密码（可选）", "New password (optional)") : t("密码", "Password")}
      <input name="password" type="password" autoComplete="new-password" required={!child} aria-describedby={child ? secretHelp : undefined} />
    </label>
    {child && <small id={secretHelp}>{t("设置新密码后，孩子需要重新登录。", "Setting a new password signs the child out.")}</small>}
  </>;
}

function TimeInputs({ child, policies }: { child?: Child; policies: TimePolicy[] }) {
  const t = useText();
  const id = useId();
  const [timePolicyId, setTimePolicyId] = useState(child?.viewing.timePolicyId ?? "");
  const policy = policies.find(({ id }) => id === timePolicyId);
  const legacyMinutes = child?.legacyDailyMinutes ?? 60;
  return <>
    <div className="parental-field">
      <label htmlFor={id}>{t("时间策略", "Time policy")}</label>
      <select id={id} name="timePolicyId" value={timePolicyId} onChange={(event) => setTimePolicyId(event.target.value)}>
        <option value="">{t(`每天 ${legacyMinutes} 分钟`, `${legacyMinutes} min every day`)}</option>
        {policies.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
      </select>
    </div>
    {policy ? <PolicyAllowance policy={policy} /> : <small>{t("可在「管理策略」设置每日额度和播放时段。", "Use Manage policies to set daily limits and time windows.")}</small>}
  </>;
}

function ContentInputs({ child }: { child?: Child }) {
  const t = useText();
  const suggestedHelp = useId();
  const blockedHelp = useId();
  return <>
    <fieldset className="parental-types">
      <legend>{t("允许观看的类型", "Allowed video types")}</legend>
      <div>{mediaTypes.map((type) => <label key={type}>
        <input type="checkbox" name="allowedTypes" value={type} defaultChecked={child ? child.viewing.allowedTypes.includes(type) : type === "movie"} />
        {t(...mediaLabels[type])}
      </label>)}</div>
    </fieldset>
    <div className="parental-keywords">
      <div className="parental-field">
        <label>{t("推荐关键词", "Suggested searches")}
          <textarea name="suggestedKeywords" rows={4} defaultValue={child?.viewing.suggestedKeywords.join("\n")} aria-describedby={suggestedHelp} />
        </label>
        <small id={suggestedHelp}>{t("每行一个。孩子可在片库点选搜索。", "One per line. This child can tap a suggestion to search.")}</small>
      </div>
      <div className="parental-field">
        <label>{t("屏蔽关键词", "Blocked keywords")}
          <textarea name="blockedKeywords" rows={4} defaultValue={child?.blockedKeywords.join("\n")} aria-describedby={blockedHelp} />
        </label>
        <small id={blockedHelp}>{t("每行一个。用于屏蔽搜索和推荐。", "One per line. These words are blocked in searches and suggestions.")}</small>
      </div>
    </div>
  </>;
}

export function AddChildDialog({ policies, busy, error, dismiss, save }: EditorProps & { error: string; save: (fields: NewChild) => void }) {
  const t = useText();
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const account = readAccount(form, data, t);
    if (!account) return;
    const { blockedKeywords, ...content } = readContent(data);
    save({ ...account, username: String(data.get("username") ?? "").trim(), blockedKeywords, viewing: { ...content, ...readTime(data) } });
  }
  return <IdentityDialog title={t("添加儿童账号", "Add child account")} busy={busy} onDismiss={dismiss} className="parental-editor">
    <form className="parental-form" method="post" onSubmit={submit}>
      <fieldset disabled={busy}>
        <legend className="sr-only">{t("儿童账号资料", "Child account details")}</legend>
        <AccountInputs />
        <TimeInputs policies={policies} />
        <ContentInputs />
      </fieldset>
      {error && <Problem>{error}</Problem>}
      <footer>
        <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
        <Button className="primary" type="submit" isPending={busy}>{busy ? t("正在保存…", "Saving…") : t("保存", "Save")}</Button>
      </footer>
    </form>
  </IdentityDialog>;
}

export function EditChildDialog({ child, policies, busy, dismiss, save }: EditorProps & { child: Child; save: (fields: ChildPatch) => Promise<boolean> }) {
  const t = useText();
  const [status, setStatus] = useState<Partial<Record<Section, { text: string; failed?: boolean }>>>({});
  const [saving, setSaving] = useState<Section>();
  const tabs = [
    { id: "account", label: t("账号", "Account"), icon: UserRound, button: t("保存账号", "Save account"), fields: <AccountInputs child={child} /> },
    { id: "time", label: t("观看时间", "Viewing time"), icon: Clock3, button: t("保存时间策略", "Save time policy"), fields: <TimeInputs child={child} policies={policies} /> },
    { id: "content", label: t("内容与搜索", "Content & search"), icon: Film, button: t("保存内容设置", "Save content settings"), fields: <ContentInputs child={child} /> },
  ] as const;
  function report(section: Section, result?: { text: string; failed?: boolean }) {
    setStatus((previous) => ({ ...previous, [section]: result }));
  }
  async function submit(section: Section, event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    let patch: ChildPatch;
    if (section === "account") {
      const account = readAccount(form, data, t);
      if (!account) return;
      patch = { section, ...account };
    } else if (section === "time") {
      patch = { section, ...readTime(data) };
    } else {
      patch = { section, ...readContent(data) };
    }
    setSaving(section);
    report(section);
    try {
      if (await save(patch)) {
        if (patch.section === "account") {
          (form.elements.namedItem("password") as HTMLInputElement).value = "";
          (form.elements.namedItem("displayName") as HTMLInputElement).value = patch.displayName;
        }
        report(section, { text: t("已保存。", "Saved.") });
      }
    } catch (error) {
      report(section, { text: message(error), failed: true });
    } finally {
      setSaving(undefined);
    }
  }
  return <IdentityDialog title={t(`编辑 ${child.displayName} 的账号`, `Edit ${child.displayName}’s account`)} busy={busy} onDismiss={dismiss} className="parental-editor">
    <SettingsTabs compact keyboardActivation="manual" label={t("儿童账号设置", "Child account settings")} items={tabs} defaultSelectedKey="account">
      {tabs.map(({ id, label, button, fields }) => <TabPanel key={id} id={id} shouldForceMount>
        <form method="post" className="parental-form" onSubmit={(event) => void submit(id, event)} onChange={() => status[id] && report(id)}>
          <fieldset disabled={busy}>
            <legend className="sr-only">{label}</legend>
            {fields}
          </fieldset>
          {status[id]?.failed && <Problem>{status[id]?.text}</Problem>}
          <footer className="parental-editor-footer">
            <span role="status">{!status[id]?.failed && status[id]?.text}</span>
            <Button className="primary" type="submit" isPending={saving === id} disabled={busy && saving !== id}>
              {saving === id ? t("正在保存…", "Saving…") : button}
            </Button>
          </footer>
        </form>
      </TabPanel>)}
    </SettingsTabs>
  </IdentityDialog>;
}
