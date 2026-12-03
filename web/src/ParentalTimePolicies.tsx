import { useId, useRef, useState, type FormEvent } from "react";
import { Pencil, Plus, Trash2 } from "lucide-react";
import IdentityDialog from "./IdentityDialog";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";

const DAY = 1440;
const MAX_RULES = 12;
const weekdays = [1, 2, 3, 4, 5];
const weekend = [6, 7];
const week = [...weekdays, ...weekend];
const dayNames: ReadonlyArray<readonly [string, string]> = [["周一", "Mon"], ["周二", "Tue"], ["周三", "Wed"], ["周四", "Thu"], ["周五", "Fri"], ["周六", "Sat"], ["周日", "Sun"]];

type Access = "allow" | "block";
type Rule = { access: Access; enabled: boolean; days: number[] } & ({ mode: "all-day" } | { mode: "hours"; startMinute: number; endMinute: number });
export type PolicyFields = { name: string; weekdayMinutes: number; weekendMinutes: number; windows: Rule[] };
export type TimePolicy = PolicyFields & { id: string };
export type EditPolicy = { type: "policy-add" } | { type: "policy-edit" | "policy-delete"; policy: TimePolicy };
type T = ReturnType<typeof useText>;
type Window = { start: number; end: number };
type Draft = { key: number; access: Access; days: number[]; enabled: boolean; allDay: boolean; start: string; end: string };

function formatTime(minute: number) {
  return `${String(Math.floor(minute / 60)).padStart(2, "0")}:${String(minute % 60).padStart(2, "0")}`;
}

function minutes(time: string) {
  const [hours, mins] = time.split(":").map(Number);
  return hours * 60 + mins;
}

function forDay(rules: Rule[], day: number, access: Access): Window[] {
  const windows: Window[] = [];
  for (const rule of rules) {
    if (!rule.enabled || rule.access !== access) continue;
    const selected = rule.days.includes(day);
    if (rule.mode === "all-day") {
      if (selected) return [{ start: 0, end: DAY }];
    } else if (rule.startMinute < rule.endMinute) {
      if (selected) windows.push({ start: rule.startMinute, end: rule.endMinute });
    } else {
      if (selected) windows.push({ start: rule.startMinute, end: DAY });
      if (rule.endMinute && rule.days.includes(day === 1 ? 7 : day - 1)) windows.push({ start: 0, end: rule.endMinute });
    }
  }
  return windows;
}

function hoursFor(policy: TimePolicy, day: number, access: Access) {
  const daily = day > 5 ? policy.weekendMinutes : policy.weekdayMinutes;
  if (!daily) return access === "allow" ? [] : [{ start: 0, end: DAY }];
  const allows = policy.windows.some((rule) => rule.enabled && rule.access === "allow")
    ? forDay(policy.windows, day, "allow") : [{ start: 0, end: DAY }];
  const blocks = forDay(policy.windows, day, "block");
  const boundaries = [...new Set([0, DAY, ...[...allows, ...blocks].flatMap(({ start, end }) => [start, end])])].sort((a, b) => a - b);
  const result: Window[] = [];
  for (const [index, start] of boundaries.slice(0, -1).entries()) {
    const covers = (window: Window) => window.start <= start && start < window.end;
    const permitted = allows.some(covers) && !blocks.some(covers);
    if (permitted !== (access === "allow")) continue;
    const previous = result.at(-1);
    const end = boundaries[index + 1];
    if (previous?.end === start) previous.end = end;
    else result.push({ start, end });
  }
  return result;
}

function countRules(rules: Rule[], t: T) {
  const count = rules.filter((rule) => rule.enabled).length;
  return count ? t(`${count} 条时段规则已启用`, `${count} ${count === 1 ? "rule" : "rules"} enabled`)
    : t("无时段限制", "No time window limits");
}

export function PolicyAllowance({ policy }: { policy: TimePolicy }) {
  const t = useText();
  return <dl className="parental-days">
    <div><dt>{t("周内每日", "Per weekday")}</dt><dd>{t(`${policy.weekdayMinutes} 分钟`, `${policy.weekdayMinutes} min`)}</dd></div>
    <div><dt>{t("周末每日", "Per weekend day")}</dt><dd>{t(`${policy.weekendMinutes} 分钟`, `${policy.weekendMinutes} min`)}</dd></div>
    <div><dt>{t("时段规则", "Time windows")}</dt><dd>{countRules(policy.windows, t)}</dd></div>
  </dl>;
}

export function TimePolicyOverview({ policies, manage }: { policies: TimePolicy[]; manage: () => void }) {
  const t = useText();
  const id = useId();
  const [selected, setSelected] = useState("");
  const [access, setAccess] = useState<Access>("block");
  const policy = policies.find(({ id }) => id === selected) ?? policies[0];
  const weekdaysLabel = access === "allow" ? t("每日可观看时段", "Daily viewing hours") : t("每日禁播时段", "Daily blackout hours");
  return <section className="parental-section" aria-labelledby="parental-overview-heading">
    <div className="parental-section-head">
      <h2 id="parental-overview-heading">{t("每周时间表", "Weekly schedule")}</h2>
      {policy && <div className="parental-policy-selector">
        <label htmlFor={id} className="sr-only">{t("查看时间策略", "View time policy")}</label>
        <select id={id} value={policy.id} onChange={(event) => setSelected(event.target.value)}>
          {policies.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
        </select>
      </div>}
    </div>
    {!policy ? <div className="parental-empty">
      <p>{t("还没有自定义时间策略。", "No custom time policies yet.")}</p>
      <Button className="secondary" onPress={manage}>{t("管理策略", "Manage policies")}</Button>
    </div> : <div className="parental-week-card">
      <PolicyAllowance policy={policy} />
      <div className="parental-week-title">
        <div className="parental-week-mode" role="group" aria-label={t("显示时段", "Show time windows")}>
          <Button className="secondary" aria-pressed={access === "allow"} onPress={() => setAccess("allow")}>{t("可观看", "Viewing hours")}</Button>
          <Button className="secondary" aria-pressed={access === "block"} onPress={() => setAccess("block")}>{t("禁播", "Blackout hours")}</Button>
        </div>
        <small>{t("服务器时区", "Server time zone")}</small>
      </div>
      <div className="parental-week-scale" aria-hidden="true"><span />
        <div>{[0, 360, 720, 1080, DAY].map((minute) => <span key={minute} style={{ insetInlineStart: `${minute / DAY * 100}%` }}>{formatTime(minute)}</span>)}</div>
      </div>
      <ul className="parental-week" role="list" aria-label={weekdaysLabel}>
        {week.map((day) => {
          const windows = hoursFor(policy, day, access);
          const times = windows.map(({ start, end }) => start === 0 && end === DAY ? t("全天", "All day") : `${formatTime(start)}–${formatTime(end)}`);
          return <li key={day} data-weekend={day > 5 || undefined}>
            <strong>{t(...dayNames[day - 1])}</strong>
            <div className="parental-week-track" aria-hidden="true">
              {windows.map(({ start, end }) => <i key={start} style={{ insetInlineStart: `${start / DAY * 100}%`, inlineSize: `${(end - start) / DAY * 100}%` }} />)}
            </div>
            <span className="parental-week-hours">{times.length ? times.join(" · ") : access === "allow" ? t("不可观看", "No viewing hours") : t("无禁播", "No blackout")}</span>
          </li>;
        })}
      </ul>
    </div>}
  </section>;
}

export function TimePolicies({ policies, assignments, edit }: {
  policies: TimePolicy[];
  assignments: (string | null)[];
  edit: (value: EditPolicy) => void;
}) {
  const t = useText();
  return <section className="parental-section" aria-labelledby="parental-policies-heading">
    <div className="parental-section-head">
      <h2 id="parental-policies-heading">{t("时间策略", "Time policies")}</h2>
      <Button className="primary" onPress={() => edit({ type: "policy-add" })}>
        <Plus size={17} aria-hidden />{t("添加时间策略", "Add time policy")}
      </Button>
    </div>
    {policies.length ? <ul className="parental-children" role="list">
      {policies.map((policy) => {
        const assigned = assignments.filter((id) => id === policy.id).length;
        return <li className="parental-child parental-policy" key={policy.id}>
          <div className="parental-policy-name">
            <h3 dir="auto">{policy.name}</h3>
            <small>{assigned ? t(`${assigned} 个儿童账号使用中`, `${assigned} ${assigned === 1 ? "child" : "children"} assigned`) : t("未分配", "Unassigned")}</small>
          </div>
          <PolicyAllowance policy={policy} />
          <div className="parental-actions">
            <Button className="secondary" aria-label={t(`编辑策略 ${policy.name}`, `Edit policy ${policy.name}`)} onPress={() => edit({ type: "policy-edit", policy })}>
              <Pencil size={16} aria-hidden />{t("编辑", "Edit")}
            </Button>
            <Button className="secondary" aria-label={t(`删除策略 ${policy.name}`, `Delete policy ${policy.name}`)} onPress={() => edit({ type: "policy-delete", policy })}>
              <Trash2 size={16} aria-hidden />{t("删除", "Delete")}
            </Button>
          </div>
        </li>;
      })}
    </ul> : <p className="parental-empty">{t("还没有自定义时间策略。", "No custom time policies yet.")}</p>}
  </section>;
}

function draft(rule: Rule | undefined, key: number): Draft {
  return {
    key, access: rule?.access ?? "block", days: rule?.days ?? weekdays, enabled: rule?.enabled ?? true, allDay: rule?.mode === "all-day",
    start: rule?.mode === "hours" ? formatTime(rule.startMinute) : "21:00",
    end: rule?.mode === "hours" ? formatTime(rule.endMinute) : "07:00",
  };
}

function equalDays(days: number[], group: number[]) {
  return days.length === group.length && group.every((day) => days.includes(day));
}

function RuleFields({ rule, index, change, remove }: {
  rule: Draft; index: number; change: (rule: Draft) => void; remove: () => void;
}) {
  const t = useText();
  const ruleType = useId();
  const label = t(`时段 ${index + 1}`, `Time window ${index + 1}`);
  const overnight = !rule.allDay && !!rule.start && !!rule.end && rule.end < rule.start;
  return <fieldset className="parental-rule" data-disabled={!rule.enabled || undefined}>
    <legend className="sr-only">{label}</legend>
    <div className="parental-rule-header">
      <div className="parental-rule-kind">
        <label htmlFor={ruleType} className="sr-only">{t("时段类型", "Window type")}</label>
        <select id={ruleType} value={rule.access} onChange={(event) => change({ ...rule, access: event.target.value as Access })}>
          <option value="allow">{t("可观看时段", "Viewing hours")}</option>
          <option value="block">{t("禁播时段", "Blackout hours")}</option>
        </select>
      </div>
      <label className="parental-check parental-rule-switch">
        <input type="checkbox" role="switch" checked={rule.enabled} onChange={(event) => change({ ...rule, enabled: event.target.checked })} aria-label={t(`启用${label}`, `Enable ${label}`)} />
        {rule.enabled ? t("已启用", "On") : t("已停用", "Off")}
      </label>
      <Button type="button" className="icon-btn" aria-label={t(`移除${label}`, `Remove ${label}`)} onPress={remove}><Trash2 size={16} aria-hidden /></Button>
    </div>
    <div className="parental-rule-presets" role="group" aria-label={t("快速选择星期", "Day presets")}>
      {[
        { days: weekdays, label: t("周内", "Weekdays") },
        { days: weekend, label: t("周末", "Weekends") },
        { days: week, label: t("每天", "Every day") },
      ].map((preset) => <button type="button" key={preset.days.length} aria-pressed={equalDays(rule.days, preset.days)} onClick={() => change({ ...rule, days: preset.days })}>{preset.label}</button>)}
    </div>
    <div className="parental-rule-days" role="group" aria-label={t("生效星期", "Days in effect")}>
      {week.map((day) => <label key={day}>
        <input type="checkbox" checked={rule.days.includes(day)} onChange={(event) => change({ ...rule, days: event.target.checked ? [...rule.days, day] : rule.days.filter((value) => value !== day) })} />
        <span>{t(...dayNames[day - 1])}</span>
      </label>)}
    </div>
    <label className="parental-check"><input type="checkbox" checked={rule.allDay} onChange={(event) => change({ ...rule, allDay: event.target.checked })} />{rule.access === "allow" ? t("全天可观看", "Allow all day") : t("全天禁播", "Block all day")}</label>
    {!rule.allDay && <div className="parental-rule-times">
      <label>{t("开始时间", "Start time")}<input type="time" value={rule.start} required onChange={(event) => change({ ...rule, start: event.target.value })} /></label>
      <label>{t("结束时间", "End time")}<input type="time" value={rule.end} required onChange={(event) => change({ ...rule, end: event.target.value })} /></label>
    </div>}
    {overnight && <small>{t("持续到次日。", "Continues into the next day.")}</small>}
  </fieldset>;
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
  const [drafts, setDrafts] = useState(() => policy?.windows.map(draft) ?? []);
  const [ruleError, setRuleError] = useState("");
  const nextKey = useRef(drafts.length);
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = event.currentTarget.elements.namedItem("name") as HTMLInputElement;
    if (!name.value.trim()) {
      name.setCustomValidity(t("请输入策略名称。", "Enter a policy name."));
      name.reportValidity();
      return;
    }
    const bad = drafts.findIndex((rule) => !rule.days.length || (!rule.allDay && rule.start === rule.end));
    if (bad >= 0) {
      setRuleError(!drafts[bad].days.length
        ? t(`请选择时段 ${bad + 1} 生效的星期。`, `Choose the days for time window ${bad + 1}.`)
        : t(`时段 ${bad + 1} 的开始和结束时间必须不同。`, `Choose different start and end times for time window ${bad + 1}.`));
      const rules = event.currentTarget.querySelectorAll<HTMLFieldSetElement>(".parental-rule");
      rules[bad]?.querySelector<HTMLInputElement>(!drafts[bad].days.length ? ".parental-rule-days input" : "input[type=time]")?.focus();
      return;
    }
    const data = new FormData(event.currentTarget);
    const windows = drafts.map<Rule>(({ access, days, enabled, allDay, start, end }) => allDay ? { access, days, enabled, mode: "all-day" }
      : { access, days, enabled, mode: "hours", startMinute: minutes(start), endMinute: minutes(end) });
    save({ name: name.value.trim(), weekdayMinutes: Number(data.get("weekdayMinutes")), weekendMinutes: Number(data.get("weekendMinutes")), windows });
  }
  if (edit.type === "policy-delete") return <IdentityDialog title={t(`删除策略「${edit.policy.name}」？`, `Delete policy “${edit.policy.name}”?`)} busy={busy} onDismiss={dismiss}>
    <p>{t("如果有孩子正在用这条策略，请先给他们分配其他策略。", "Reassign any children using this policy before deleting it.")}</p>
    {error && <Problem>{error}</Problem>}
    <footer>
      <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
      <Button className="identity-danger" disabled={busy} onPress={() => save()}>{busy ? t("正在删除…", "Deleting…") : t("删除策略", "Delete policy")}</Button>
    </footer>
  </IdentityDialog>;
  return <IdentityDialog title={policy ? t("编辑时间策略", "Edit time policy") : t("添加时间策略", "Add time policy")} busy={busy} onDismiss={dismiss} className="parental-editor">
    <form className="parental-form" method="post" onSubmit={submit}>
      <fieldset disabled={busy}>
        <legend className="sr-only">{t("时间策略设置", "Time policy settings")}</legend>
        <label>{t("策略名称", "Policy name")}
          <input name="name" required maxLength={40} defaultValue={policy?.name} onInput={(event) => event.currentTarget.setCustomValidity("")} />
        </label>
        <div className="parental-policy-inputs">
          <label>{t("周一至周五（分钟／天）", "Mon–Fri (min per day)")}
            <input name="weekdayMinutes" type="number" min={0} max={DAY} step={1} inputMode="numeric" defaultValue={policy?.weekdayMinutes ?? 60} required aria-describedby={help} />
          </label>
          <label>{t("周六和周日（分钟／天）", "Sat–Sun (min per day)")}
            <input name="weekendMinutes" type="number" min={0} max={DAY} step={1} inputMode="numeric" defaultValue={policy?.weekendMinutes ?? 60} required aria-describedby={help} />
          </label>
        </div>
        <small id={help}>{t("0 分钟表示当天禁播。额度按服务器时区在午夜重置。", "Zero minutes blocks playback that day. Limits reset at midnight in the server’s time zone.")}</small>
        <section className="parental-rule-section" aria-label={t("播放时段", "Time windows")}>
          <div className="parental-section-head">
            <h3>{t("播放时段", "Time windows")}</h3>
            <Button type="button" className="secondary" disabled={drafts.length >= MAX_RULES} onPress={() => {
              const rule = draft(undefined, nextKey.current++);
              setDrafts((previous) => [...previous, rule]);
            }}><Plus size={16} aria-hidden />{t("添加时段", "Add time window")}</Button>
          </div>
          <small>{t("启用可观看时段后，只能在这些时段播放。重叠时以禁播为准。", "When viewing hours are enabled, playback is allowed only during those hours. Blackout hours take priority.")}</small>
          {drafts.length ? <div className="parental-rules">
            {drafts.map((rule, index) => <RuleFields key={rule.key} rule={rule} index={index} change={(next) => {
              setRuleError("");
              setDrafts((previous) => previous.map((value) => value.key === rule.key ? next : value));
            }} remove={() => {
              setRuleError("");
              setDrafts((previous) => previous.filter((value) => value.key !== rule.key));
            }} />)}
          </div> : <small>{t("未设置播放时段。", "No time windows configured.")}</small>}
          {ruleError && <Problem>{ruleError}</Problem>}
        </section>
      </fieldset>
      {error && <Problem>{error}</Problem>}
      <footer>
        <Button className="secondary" type="button" disabled={busy} onPress={dismiss}>{t("取消", "Cancel")}</Button>
        <Button className="primary" type="submit" isPending={busy}>{busy ? t("正在保存…", "Saving…") : t("保存策略", "Save policy")}</Button>
      </footer>
    </form>
  </IdentityDialog>;
}
