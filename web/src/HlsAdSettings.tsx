import { useId, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Plus, Trash2 } from "lucide-react";
import { Switch } from "react-aria-components";
import { Link, useNavigate } from "react-router-dom";
import PluginPage from "./PluginPage";
import { api, ApiError, client, message, query, useApi, type Session, type Source } from "./api";
import { cacheKey } from "./player-tools/videoCache";
import { setPluginEnabled, usePlugins, type Plugin } from "./plugins";
import { useText } from "./preferences";
import { Button, Empty, Problem, Waiting } from "./ui";
import "./plugins.css";
import "./hls-ad-settings.css";

type Rule = { source: string; kind: "contains" | "regex"; pattern: string };
type Settings = { automatic: boolean; keywordPreset: boolean; keywordPresetSupported: boolean; rules: Rule[]; manualSupported: boolean };
type Draft = { automatic: boolean; keywordPreset: boolean; rules: Array<Rule & { id: number }> };
const endpoint = "/api/hls-ad-filter/settings";
const maxRules = 32;
const maxPatternBytes = 256;
const encoder = new TextEncoder();

function AdFilterSwitch({ label, hint, selected, change, name, pending, disabled }: {
  label: string;
  hint: string;
  selected: boolean;
  change: (next: boolean) => void;
  name?: string;
  pending?: boolean;
  disabled?: boolean;
}) {
  const id = useId();
  return <Switch className="plugin-toggle" name={name} isSelected={selected}
    isReadOnly={pending} isDisabled={disabled} onChange={change}
    aria-labelledby={`${id}-label`} aria-describedby={`${id}-hint`}>
    <span className="plugin-label">
      <span id={`${id}-label`}>{label}</span>
      <small id={`${id}-hint`}>{hint}</small>
    </span>
    <span className="plugin-switch" aria-hidden="true"><i /></span>
  </Switch>;
}

function PluginSwitch({ user, plugin, label, hint, disabled }: {
  user: string;
  plugin: Plugin;
  label: string;
  hint: string;
  disabled?: boolean;
}) {
  const t = useText();
  const saving = useRef(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<unknown>();
  const [saved, setSaved] = useState(false);
  async function change(next: boolean) {
    if (saving.current) return;
    saving.current = true;
    setPending(true);
    setError(undefined);
    setSaved(false);
    try {
      await setPluginEnabled(user, plugin.id, next);
      setSaved(true);
    } catch (err) {
      setError(err);
    } finally {
      saving.current = false;
      setPending(false);
    }
  }
  return <div className="hls-option">
    <AdFilterSwitch label={label} hint={hint} selected={plugin.enabled} change={change} pending={pending} disabled={disabled} />
    <span className="sr-only" role="status">{pending ? t("正在保存", "Saving") : saved ? t("已保存", "Saved") : ""}</span>
    {error !== undefined && <p className="plugin-error" role="alert">{message(error)}</p>}
  </div>;
}

function settingsDraft(settings: Settings): Draft {
  return { automatic: settings.automatic, keywordPreset: settings.keywordPreset, rules: settings.rules.map((rule, id) => ({ ...rule, id })) };
}

function Editor({ user, persisted, enabled, learning }: { user: string; persisted: Settings; enabled: boolean; learning?: Plugin }) {
  const t = useText();
  const sources = useApi<Source[]>(query("/api/sources", { expectedUser: user }));
  const [draft, setDraft] = useState<Draft>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<unknown>();
  const [saved, setSaved] = useState(false);
  const [invalid, setInvalid] = useState<{ id: number; message: string }>();
  const rowId = useRef(maxRules);
  const saving = useRef(false);
  const form = useRef<HTMLFormElement>(null);
  const ruleFocus = useRef<number | "add" | undefined>(undefined);
  const value = draft ?? settingsDraft(persisted);
  const manual = persisted.manualSupported;
  const learningPaused = !enabled || !value.automatic || !persisted.automatic;
  const options = sources.data ?? [];
  const rules = value.rules.map(({ source, kind, pattern }) => ({ source, kind, pattern }));
  const changed = value.automatic !== persisted.automatic || value.keywordPreset !== persisted.keywordPreset || rules.length !== persisted.rules.length ||
    rules.some(({ source, kind, pattern }, index) => {
      const savedRule = persisted.rules[index];
      return source !== savedRule.source || kind !== savedRule.kind || pattern !== savedRule.pattern;
    });

  useLayoutEffect(() => {
    const target = ruleFocus.current;
    if (target === undefined) return;
    ruleFocus.current = undefined;
    form.current?.querySelector<HTMLElement>(target === "add" ? "[data-add-rule]" : `[data-rule-source="${target}"]`)?.focus();
  }, [draft]);
  useLayoutEffect(() => {
    if (!pending && invalid)
      form.current?.querySelector<HTMLInputElement>(`[data-rule-pattern="${invalid.id}"]`)?.focus();
  }, [invalid, pending]);

  function update(next: Draft) {
    setDraft(next);
    setError(undefined);
    setSaved(false);
  }

  function changeRule(id: number, patch: Partial<Rule>) {
    if (invalid?.id === id && (patch.pattern !== undefined || patch.kind !== undefined)) setInvalid(undefined);
    update({ ...value, rules: value.rules.map((rule) => rule.id === id ? { ...rule, ...patch } : rule) });
  }

  function addRule() {
    const id = rowId.current++;
    ruleFocus.current = id;
    update({ ...value, rules: [...value.rules, { id, source: options.length === 1 ? options[0].key : "", kind: "contains", pattern: "" }] });
  }

  function removeRule(index: number, id: number) {
    if (invalid?.id === id) setInvalid(undefined);
    ruleFocus.current = value.rules[index + 1]?.id ?? value.rules[index - 1]?.id ?? "add";
    update({ ...value, rules: value.rules.filter((rule) => rule.id !== id) });
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!changed || saving.current) return;
    const invalidRule = manual && value.rules.find(({ pattern }) => !pattern.trim() || encoder.encode(pattern).length > maxPatternBytes);
    if (invalidRule) {
      setInvalid({ id: invalidRule.id, message: t("请输入非空匹配内容，最多 256 字节。", "Enter a non-empty pattern of up to 256 bytes.") });
      return;
    }
    saving.current = true;
    setPending(true);
    setError(undefined);
    setSaved(false);
    try {
      const settings = await api<Settings>(query(endpoint, { expectedUser: user }), {
        method: "PUT",
        body: JSON.stringify({ automatic: value.automatic, keywordPreset: value.keywordPreset, rules }),
      });
      if (client.getQueryData<Session>(["/api/session"])?.username === user) {
        client.setQueryData([endpoint, user], settings);
        void client.invalidateQueries({ queryKey: cacheKey(user) });
        setDraft(undefined);
        setSaved(true);
      }
    } catch (err) {
      const reason = err instanceof ApiError && err.status === 400 && err.message;
      const invalidRegex = reason && reason.match(/^Invalid regular expression in ad rule (\d+)$/);
      const matchesEmpty = reason && reason.match(/^Ad rule (\d+) matches an empty string$/);
      const index = Number((invalidRegex || matchesEmpty || [])[1]) - 1;
      const rule = value.rules[index];
      if (rule) {
        setInvalid({ id: rule.id, message: invalidRegex
          ? t("正则表达式无效，请检查匹配内容。", "The regular expression is invalid. Check the pattern.")
          : t("规则会匹配空字符串。请缩小匹配范围。", "This rule matches an empty string. Narrow the pattern.") });
      } else {
        setError(err);
      }
    } finally {
      saving.current = false;
      setPending(false);
    }
  }

  return <form ref={form} className="hls-settings-form" method="post" onSubmit={save} aria-labelledby="hls-settings-rules">
    <div className="hls-option-panel">
      <div className="hls-option">
        <AdFilterSwitch name="automatic" label={t("自动识别广告", "Detect ads automatically")}
          hint={t("首播也检测。已确认的指纹可加快匹配。", "Detect ads on the first play. Confirmed fingerprints speed up matching.")}
          selected={value.automatic} change={(automatic) => update({ ...value, automatic })} pending={pending} />
      </div>
      {learning && <PluginSwitch key={learning.id} user={user} plugin={learning} disabled={learningPaused}
        label={t("自动学习广告指纹", "Learn ad fingerprints automatically")}
        hint={learningPaused ? t("启用去广告并保存自动识别后可调整。", "Available when filtering and automatic detection are enabled.")
          : t("跨作品确认后，保存指纹以供复用。", "Save fingerprints confirmed across titles for later playback.")} />}
    </div>
    {persisted.keywordPresetSupported && <div className="hls-option hls-option-panel">
      <AdFilterSwitch name="keyword-preset" label={t("内置广告关键词", "Built-in ad keywords")}
        hint={t("按分片地址匹配 /ad/、/ads/ 等常见广告词，可单独启用。", "Match common ad terms such as /ad/ and /ads/ in segment addresses.")}
        selected={value.keywordPreset} change={(keywordPreset) => update({ ...value, keywordPreset })} pending={pending} />
    </div>}
    <section className="hls-rules" aria-labelledby="hls-settings-rules">
      <header className="hls-rule-heading">
        <div>
          <h2 id="hls-settings-rules">{t("手动规则", "Manual rules")}</h2>
          <p>{t("按片源匹配 HLS 分片地址，默认区分大小写。可在关闭自动识别时单独使用。", "Match HLS segment addresses by source. Rules are case-sensitive by default and can run on their own.")}</p>
        </div>
        {manual && <Button className="secondary" type="button" data-add-rule
          disabled={pending || !options.length || rules.length >= maxRules} onPress={addRule}>
          <Plus size={17} aria-hidden />{t("添加规则", "Add rule")}
        </Button>}
      </header>
      {!manual && <div className="hls-rule-notice">
        <p>{t("当前插件版本尚不支持手动规则。升级 HLS 去广告插件后即可编辑。", "This plugin version cannot apply manual rules. Update the HLS ad filter to edit them.")}</p>
        <Link className="text-action" to="/plugins?tab=market">{t("打开插件市场", "Open plugin market")}</Link>
      </div>}
      {manual && sources.isError && <Problem retry={() => void sources.refetch()}>{t("无法读取片源。", "Could not load sources.")}</Problem>}
      {manual && sources.isPending && <Waiting>{t("正在读取片源…", "Loading sources…")}</Waiting>}
      {manual && sources.isSuccess && !options.length && <p className="hls-rule-empty">{t("添加可用影视源后即可创建规则。", "Add a video source to create a rule.")}</p>}
      {manual && options.length > 0 && !value.rules.length && <p className="hls-rule-empty">{t("还没有手动规则。", "No manual rules yet.")}</p>}
      {value.rules.length > 0 && <ol className="hls-rule-list">
        {value.rules.map((rule, index) => {
          const inputId = `hls-pattern-${rule.id}`;
          const showError = invalid?.id === rule.id;
          return <li key={rule.id}>
            <fieldset className="hls-rule" disabled={!manual || pending}>
              <legend className="sr-only">{t(`规则 ${index + 1}`, `Rule ${index + 1}`)}</legend>
              <label>
                {t("片源", "Source")}
                <select name={`source-${rule.id}`} data-rule-source={rule.id} required value={rule.source}
                  onChange={(event) => changeRule(rule.id, { source: event.currentTarget.value })}>
                  <option value="" disabled>{t("选择片源", "Choose a source")}</option>
                  {rule.source && !options.some(({ key }) => key === rule.source) &&
                    <option value={rule.source}>{t(`${rule.source}（当前不可用）`, `${rule.source} (unavailable)`)}</option>}
                  {options.map(({ key, name }) => <option key={key} value={key}>{name || key}</option>)}
                </select>
              </label>
              <label>
                {t("匹配方式", "Match type")}
                <select name={`kind-${rule.id}`} value={rule.kind} onChange={(event) => changeRule(rule.id, { kind: event.currentTarget.value === "regex" ? "regex" : "contains" })}>
                  <option value="contains">{t("包含文字", "Contains text")}</option>
                  <option value="regex">{t("正则表达式", "Regular expression")}</option>
                </select>
              </label>
              <label className="hls-rule-pattern">
                {t("匹配内容", "Pattern")}
                <input id={inputId} name={`pattern-${rule.id}`} data-rule-pattern={rule.id} type="text"
                  value={rule.pattern} required maxLength={maxPatternBytes} dir="ltr"
                  placeholder={rule.kind === "contains" ? "/ads/" : undefined}
                  autoCapitalize="none" autoCorrect="off" spellCheck={false}
                  aria-invalid={showError || undefined} aria-describedby={showError ? `${inputId}-error` : undefined}
                  onChange={(event) => changeRule(rule.id, { pattern: event.currentTarget.value })} />
              </label>
              {manual && <button className="icon-btn hls-rule-remove" type="button"
                aria-label={t(`删除规则 ${index + 1}`, `Remove rule ${index + 1}`)} title={t("删除规则", "Remove rule")}
                onClick={() => removeRule(index, rule.id)}><Trash2 size={17} aria-hidden /></button>}
              {showError && <p className="hls-rule-error" id={`${inputId}-error`} role="alert">{invalid.message}</p>}
            </fieldset>
          </li>;
        })}
      </ol>}
      {manual && rules.length > 0 && <small>{t("最多 32 条规则，每条匹配内容最多 256 字节。", "Up to 32 rules, with up to 256 bytes per pattern.")}</small>}
    </section>
    {error !== undefined && <Problem>{message(error)}</Problem>}
    {!enabled && <p className="hls-save-hint">{t("HLS 去广告已关闭。你可以先保存设置，开启插件后生效。", "The HLS ad filter is off. You can save settings now and turn the filter on later.")}</p>}
    <div className="hls-save-actions">
      <Button className="primary" type="submit" disabled={pending || !changed}>
        {pending ? t("正在保存…", "Saving…") : t("保存设置", "Save settings")}
      </Button>
      {changed && <Button className="secondary" type="button" disabled={pending} onPress={() => {
        setDraft(undefined);
        setError(undefined);
        setInvalid(undefined);
      }}>{t("撤销修改", "Discard changes")}</Button>}
      <p role="status">{saved ? t("设置已保存。", "Settings saved.") : ""}</p>
    </div>
  </form>;
}

export default function HlsAdSettings() {
  const t = useText();
  const navigate = useNavigate();
  const { user, list } = usePlugins();
  const plugin = list.data?.plugins.find(({ id }) => id === "hls-ad-filter");
  const learning = list.data?.plugins.find(({ id }) => id === "hls-ad-fingerprint");
  const settings = useQuery({
    queryKey: [endpoint, user],
    queryFn: ({ signal }) => api<Settings>(query(endpoint, { expectedUser: user }), { cache: "no-store", signal }),
    enabled: !!plugin && !plugin.page,
    staleTime: 0,
    retry: false,
  });
  if (plugin?.page) {
    const url = query(endpoint, { expectedUser: user });
    return <PluginPage plugin={plugin} user={user} title={t("HLS 去广告", "HLS ad filter")} onCall={async (method, params) => {
      switch (method) {
        case "hls.read": return {
          enabled: plugin.enabled, learning: learning?.enabled,
          settings: await api<Settings>(url, { cache: "no-store" }),
        };
        case "sources.list": return (await api<Source[]>(query("/api/sources", { expectedUser: user })))
          .map(({ key, name }) => ({ key, name }));
        case "hls.enable":
        case "hls.learn": {
          const target = method === "hls.enable" ? plugin : learning;
          if (target && typeof params === "boolean") return setPluginEnabled(user, target.id, params);
          break;
        }
        case "hls.save": {
          const next = await api<Settings>(url, { method: "PUT", body: JSON.stringify(params) });
          if (client.getQueryData<Session>(["/api/session"])?.username === user) {
            client.setQueryData([endpoint, user], next);
            void client.invalidateQueries({ queryKey: cacheKey(user) });
          }
          return next;
        }
        case "plugins.open": return navigate("/plugins");
        case "market.open": return navigate("/plugins?tab=market");
      }
      throw new Error("Unsupported HLS action");
    }} />;
  }
  return <div className="hls-settings">
    <header className="hls-settings-header">
      <nav aria-label={t("上级页面", "Parent page")}>
        <Link className="text-action hls-back" to="/plugins"><ArrowLeft size={17} aria-hidden />{t("插件", "Plugins")}</Link>
      </nav>
      <h1>{t("HLS 去广告", "HLS ad filter")}</h1>
      <p>{t("插件开关和指纹学习即时保存。其他更改请点击「保存设置」。", "The plugin switch and fingerprint setting save immediately. Use Save settings for other changes.")}</p>
    </header>
    {list.isError && <Problem retry={() => void list.refetch()}>{message(list.error)}</Problem>}
    {list.isPending && <Waiting />}
    {list.isSuccess && !plugin && <Empty figure="filter" title={t("HLS 去广告插件不可用", "HLS ad filter unavailable")}
      action={<Link className="text-action" to="/plugins?tab=market">{t("打开插件市场", "Open plugin market")}</Link>} />}
    {plugin && <div className="hls-option-panel">
      <PluginSwitch key={`${user}:${plugin.id}`} user={user} plugin={plugin} label={t("启用 HLS 去广告", "Enable HLS ad filtering")}
        hint={t("关闭会暂停账号的全部去广告。", "Turn off to pause all HLS ad filtering for your account.")} />
    </div>}
    {plugin && settings.isPending && <Waiting />}
    {plugin && settings.isError && !settings.data && <Problem retry={() => void settings.refetch()}>{message(settings.error)}</Problem>}
    {plugin && settings.data && <Editor key={user} user={user} persisted={settings.data} enabled={plugin.enabled} learning={learning} />}
  </div>;
}
