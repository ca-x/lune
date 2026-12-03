import { useId, type FormEvent } from "react";
import { Pencil, Plus, Trash2 } from "lucide-react";
import IdentityDialog from "./IdentityDialog";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";

export type PolicyFields = { name: string; weekdayMinutes: number; weekendMinutes: number };
export type TimePolicy = PolicyFields & { id: string };
export type EditPolicy = { type: "policy-add" } | { type: "policy-edit" | "policy-delete"; policy: TimePolicy };

export function TimePolicies({ policies, assignments, edit }: {
  policies: TimePolicy[];
  assignments: (string | null)[];
  edit: (value: EditPolicy) => void;
}) {
  const t = useText();
  const heading = useId();
  return (
    <section className="parental-section" aria-labelledby={heading}>
      <div className="parental-section-head">
        <div>
          <h2 id={heading}>{t("时间策略", "Time policies")}</h2>
          <p>{t("设置周内和周末的每日额度，再分配给儿童。", "Set weekday and weekend limits, then assign a policy to each child.")}</p>
        </div>
        <Button className="secondary" onPress={() => edit({ type: "policy-add" })}>
          <Plus size={17} aria-hidden />{t("添加时间策略", "Add time policy")}
        </Button>
      </div>
      {policies.length ? (
        <ul className="parental-children" role="list">
          {policies.map((policy) => {
            const assigned = assignments.filter((id) => id === policy.id).length;
            return (
              <li className="parental-child parental-policy" key={policy.id}>
                <div className="parental-policy-name">
                  <h3 dir="auto">{policy.name}</h3>
                  <small>{assigned ? t(`${assigned} 个儿童账号使用中`, `${assigned} ${assigned === 1 ? "child" : "children"} assigned`) : t("未分配", "Unassigned")}</small>
                </div>
                <dl className="parental-days">
                  <div><dt>{t("周一至周五", "Mon–Fri")}</dt><dd>{t(`${policy.weekdayMinutes} 分钟`, `${policy.weekdayMinutes} min`)}</dd></div>
                  <div><dt>{t("周六和周日", "Sat–Sun")}</dt><dd>{t(`${policy.weekendMinutes} 分钟`, `${policy.weekendMinutes} min`)}</dd></div>
                </dl>
                <div className="parental-actions">
                  <Button className="secondary" aria-label={t(`编辑策略 ${policy.name}`, `Edit policy ${policy.name}`)} onPress={() => edit({ type: "policy-edit", policy })}>
                    <Pencil size={16} aria-hidden />{t("编辑", "Edit")}
                  </Button>
                  <Button className="secondary" aria-label={t(`删除策略 ${policy.name}`, `Delete policy ${policy.name}`)} onPress={() => edit({ type: "policy-delete", policy })}>
                    <Trash2 size={16} aria-hidden />{t("删除", "Delete")}
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      ) : <p className="parental-empty">{t("还没有自定义时间策略。", "No custom time policies yet.")}</p>}
    </section>
  );
}

export function TimePolicyDialog({ edit, busy, error, dismiss, save }: {
  edit: EditPolicy;
  busy: boolean;
  error: string;
  dismiss: () => void;
  save: (fields?: PolicyFields) => void;
}) {
  const t = useText();
  const help = useId();
  const policy = edit.type === "policy-add" ? undefined : edit.policy;
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = event.currentTarget.elements.namedItem("name") as HTMLInputElement;
    if (!name.value.trim()) {
      name.setCustomValidity(t("请输入策略名称。", "Enter a policy name."));
      name.reportValidity();
      return;
    }
    const data = new FormData(event.currentTarget);
    save({ name: name.value.trim(), weekdayMinutes: Number(data.get("weekdayMinutes")), weekendMinutes: Number(data.get("weekendMinutes")) });
  }
  if (edit.type === "policy-delete") return (
    <IdentityDialog title={t(`删除策略「${edit.policy.name}」？`, `Delete policy “${edit.policy.name}”?`)} busy={busy} onDismiss={dismiss}>
      <p>{t("如果有孩子正在用这条策略，请先给他们分配其他策略。", "Reassign any children using this policy before deleting it.")}</p>
      {error && <Problem>{error}</Problem>}
      <footer>
        <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
        <Button className="identity-danger" disabled={busy} onPress={() => save()}>{busy ? t("正在删除…", "Deleting…") : t("删除策略", "Delete policy")}</Button>
      </footer>
    </IdentityDialog>
  );
  return (
    <IdentityDialog title={policy ? t("编辑时间策略", "Edit time policy") : t("添加时间策略", "Add time policy")} busy={busy} onDismiss={dismiss}>
      <form className="parental-form" method="post" onSubmit={submit}>
        <fieldset disabled={busy}>
          <legend className="sr-only">{t("时间策略设置", "Time policy settings")}</legend>
          <label>{t("策略名称", "Policy name")}
            <input name="name" required maxLength={40} defaultValue={policy?.name} onInput={(event) => event.currentTarget.setCustomValidity("")} />
          </label>
          <div className="parental-policy-inputs">
            <label>{t("周一至周五（分钟／天）", "Mon–Fri (min per day)")}
              <input name="weekdayMinutes" type="number" min={0} max={1440} step={1} inputMode="numeric" defaultValue={policy?.weekdayMinutes ?? 60} required aria-describedby={help} />
            </label>
            <label>{t("周六和周日（分钟／天）", "Sat–Sun (min per day)")}
              <input name="weekendMinutes" type="number" min={0} max={1440} step={1} inputMode="numeric" defaultValue={policy?.weekendMinutes ?? 60} required aria-describedby={help} />
            </label>
          </div>
          <small id={help}>{t("设为 0 分钟时当天无法播放。按服务器时区在午夜重置额度。", "Set 0 minutes to turn off playback on those days. Limits reset at midnight in the server’s time zone.")}</small>
        </fieldset>
        {error && <Problem>{error}</Problem>}
        <footer>
          <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
          <Button className="primary" type="submit" disabled={busy}>{busy ? t("正在保存…", "Saving…") : t("保存策略", "Save policy")}</Button>
        </footer>
      </form>
    </IdentityDialog>
  );
}
