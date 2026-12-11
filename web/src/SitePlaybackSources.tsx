import { useRef, useState, type FormEvent } from "react";
import { Save } from "lucide-react";
import { api, ApiError, client, message, query, useApi } from "./api";
import { useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import { refreshPluginCatalog } from "./plugins";
import { Button, Empty, Problem, TextInput } from "./ui";

type Config = Record<string, unknown>;
type Kind = "cms" | "emby";
type Flags = { adult: boolean; disabled: boolean };
type Source = Flags & { kind: Kind; key: string; name: string };
type Change = Pick<Source, "kind" | "key"> & Partial<Flags>;
type Directory = Record<Kind, Omit<Source, "kind">[]> & { revision: string };

const sourceId = ({ kind, key }: Pick<Source, "kind" | "key">) => `${kind}:${key}`;

function isRecord(value: unknown): value is Config {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function sourceRows(value: unknown, id: "key" | "id"): [string, Config][] {
  if (Array.isArray(value)) {
    return value.flatMap((row) => isRecord(row) && typeof row[id] === "string" && row[id]
      ? [[row[id], row]] : []);
  }
  return id === "key" && isRecord(value)
    ? Object.entries(value).filter((entry): entry is [string, Config] => isRecord(entry[1])) : [];
}

export function cmsSourceEntries(config?: Config) {
  return sourceRows(config && Object.hasOwn(config, "SourceConfig") ? config.SourceConfig : config?.api_site, "key");
}

function configRows(config: Config) {
  const emby = isRecord(config.emby) ? config.emby.sources : undefined;
  return [
    ...cmsSourceEntries(config).map(([key, row]) => ({ kind: "cms" as const, key, row })),
    ...sourceRows(emby, "id").map(([key, row]) => ({ kind: "emby" as const, key, row })),
  ];
}

function BulkSources({ sources, apply, busy, notice }: {
  sources: Source[];
  apply: (changes: Change[]) => void;
  busy: boolean;
  notice?: string;
}) {
  const t = useText();
  const [filter, setFilter] = useState("");
  const [selection, setSelection] = useState<ReadonlySet<string>>(new Set());
  const search = filter.trim().toLowerCase();
  const visible = sources.filter(({ kind, name, key }) => `${name} ${key} ${kind}`.toLowerCase().includes(search));
  const selected = sources.filter((source) => selection.has(sourceId(source)));
  const hidden = selected.length - visible.filter((source) => selection.has(sourceId(source))).length;
  const allVisibleSelected = visible.every((source) => selection.has(sourceId(source)));
  const actions: { field: keyof Flags; value: boolean; label: string }[] = [
    { field: "adult", value: true, label: t("标记为 18+", "Mark as 18+") },
    { field: "adult", value: false, label: t("取消成人标记", "Remove adult label") },
    { field: "disabled", value: false, label: t("站点启用", "Enable for site") },
    { field: "disabled", value: true, label: t("站点停用", "Disable for site") },
  ];
  function updateSelection(id: string, checked: boolean) {
    setSelection((previous) => {
      const next = new Set(previous);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  return (
    <section className="site-source-bulk">
      <h2>{t("批量维护", "Bulk maintenance")}</h2>
      {!sources.length ? <Empty figure="sources" title={t("暂无站点播放源", "No site playback sources")} /> : (
        <>
          <search>
            <label>
              {t("筛选播放源", "Filter playback sources")}
              <TextInput type="search" value={filter} onChange={(event) => setFilter(event.target.value)}
                placeholder={t("名称、标识或类型", "Name, key or type")} autoComplete="off" />
            </label>
          </search>
          <div className="playback-bulk">
            <div className="playback-bulk-selection">
              <Button className="secondary" type="button" aria-disabled={busy || allVisibleSelected} onPress={() => {
                if (!busy && !allVisibleSelected) {
                  setSelection((previous) => new Set([...previous, ...visible.map(sourceId)]));
                }
              }}>{search ? t("全选筛选结果", "Select all matches") : t("全选", "Select all")}</Button>
              <Button className="secondary" type="button" aria-disabled={busy || !selected.length} onPress={() => {
                if (!busy) setSelection(new Set());
              }}>{t("清除选择", "Clear selection")}</Button>
              <small role="status">
                {t(`已选 ${selected.length} 项`, `${selected.length} selected`)}
                {hidden > 0 && t(` · ${hidden} 项在筛选范围外`, ` · ${hidden} outside the filter`)}
              </small>
            </div>
            <div className="playback-bulk-actions">
              {actions.map(({ field, value, label }) => {
                const changes = selected.filter((source) => source[field] !== value)
                  .map(({ kind, key }) => ({ kind, key, [field]: value }));
                const disabled = busy || !changes.length;
                return <Button key={label} className="secondary" type="button" aria-disabled={disabled}
                  onPress={() => { if (!disabled) apply(changes); }}>{label}</Button>;
              })}
            </div>
          </div>
          {visible.length ? (
            <fieldset className="site-source-options" disabled={busy}>
              <legend className="sr-only">{t("选择站点播放源", "Select site playback sources")}</legend>
              {visible.map((source) => {
                const id = sourceId(source);
                return (
                  <label className="site-source-option" key={id}>
                    <input type="checkbox" checked={selection.has(id)}
                      onChange={(event) => updateSelection(id, event.target.checked)} />
                    <span className="site-source-info">
                      <span>{source.name}</span>
                      <span className="site-source-meta">
                        <small>{source.kind === "cms" ? "CMS" : "Emby"} · {source.key}</small>
                        {source.adult && <small className="site-source-adult">18+</small>}
                        {source.disabled && <small>{t("已停用", "Disabled")}</small>}
                      </span>
                    </span>
                  </label>
                );
              })}
            </fieldset>
          ) : <p className="site-source-empty" role="status">{t("没有匹配的播放源。", "No matching playback sources.")}</p>}
        </>
      )}
      <p className="playback-bulk-status" role="status">{notice}</p>
    </section>
  );
}

function draftNotice(t: ReturnType<typeof useText>, count: number) {
  return t(`已更新 ${count} 项草稿。保存配置后生效。`,
    `Updated ${count} ${count === 1 ? "source" : "sources"} in the draft. Save to apply.`);
}

export function OwnerSourceBulk({ config, edit, busy, changed }: {
  config: Config;
  edit: (value: Config) => void;
  busy: boolean;
  changed: boolean;
}) {
  const t = useText();
  const [count, setCount] = useState(0);
  const sources = new Map<string, Source>();
  for (const { kind, key, row } of configRows(config)) {
    const id = sourceId({ kind, key });
    if (!sources.has(id)) sources.set(id, {
      kind, key, name: typeof row.name === "string" && row.name ? row.name : key,
      adult: row.is_adult === true, disabled: row.disabled === true,
    });
  }
  return <BulkSources sources={[...sources.values()]} busy={busy}
    notice={changed && count ? draftNotice(t, count) : undefined}
    apply={(changes) => {
      const next = structuredClone(config);
      const byId = new Map(changes.map((change) => [sourceId(change), change]));
      for (const { kind, key, row } of configRows(next)) {
        const change = byId.get(sourceId({ kind, key }));
        if (change?.adult !== undefined) row.is_adult = change.adult;
        if (change?.disabled !== undefined) row.disabled = change.disabled;
      }
      setCount(changes.length);
      edit(next);
    }} />;
}

export function DelegatedSourceMaintenance({ user }: { user: string }) {
  const t = useText();
  const path = query("/api/admin/playback-sources/maintenance", { expectedUser: user });
  const directory = useApi<Directory>(path);
  const [draft, setDraft] = useState<{ base: Directory; changes: Map<string, Change> }>();
  const [error, setError] = useState<unknown>();
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const saving = useRef(false);
  const base = draft?.base ?? directory.data;
  const problem = error ?? directory.error;

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!draft?.changes.size || saving.current) return;
    saving.current = true;
    setBusy(true);
    setError(undefined);
    try {
      const updated = await api<Directory>(path, {
        method: "PATCH",
        headers: { "If-Match": draft.base.revision },
        body: JSON.stringify([...draft.changes.values()]),
      });
      void refreshPluginCatalog();
      await client.cancelQueries({ queryKey: [path], exact: true });
      client.setQueryData([path], updated);
      setDraft(undefined);
      setNotice(t("已保存", "Saved"));
      void client.invalidateQueries({ predicate: ({ queryKey: [key, endpoint] }) =>
        (key === "integrations" && typeof endpoint === "string" && /^\/api\/(emby\/|tvbox\/status)/.test(endpoint)) ||
        (typeof key === "string" && key !== path && /^\/api\/(admin\/playback-sources|sources|source-browser|detail|discovery\/providers)/.test(key)),
      });
    } catch (failure) {
      setError(failure);
    } finally {
      setBusy(false);
      saving.current = false;
    }
  }

  if (problem instanceof ApiError && problem.status === 409) {
    return <Problem retry={() => location.reload()}>
      {t("当前登录账号已变更。请刷新页面后继续。", "The active account changed. Reload the page to continue.")}
    </Problem>;
  }
  if (!base) {
    return problem ? (
      <Problem retry={() => directory.refetch()}>{message(problem)}</Problem>
    ) : (
      <ListSkeleton count={3} label={t("正在读取站点播放源…", "Loading site playback sources…")} />
    );
  }
  const conflict = problem instanceof ApiError && problem.status === 412;
  const sources: Source[] = (["cms", "emby"] as const).flatMap((kind) => base[kind].map((row) => ({ ...row, kind })));

  return (
    <section className="admin-section identity-config">
      <BulkSources busy={busy || conflict} sources={sources.map((source) => ({ ...source, ...draft?.changes.get(sourceId(source)) }))}
        notice={notice} apply={(changes) => {
          const next = new Map(draft?.changes);
          for (const change of changes) {
            const id = sourceId(change);
            next.set(id, { ...next.get(id), ...change });
          }
          setDraft({ base, changes: next });
          setNotice(draftNotice(t, changes.length));
          setError(undefined);
        }} />
      {problem != null && <Problem>{conflict
        ? t("站点播放源已更新。请载入最新配置，再重新应用更改。", "Site playback sources have changed. Load the latest configuration, then apply your changes again.")
        : message(problem)}</Problem>}
      {conflict && <Button className="secondary" type="button" disabled={directory.isFetching} onPress={async () => {
        const latest = await directory.refetch();
        if (latest.isError) return;
        setDraft(undefined);
        setError(undefined);
        setNotice("");
      }}>{t("舍弃草稿并载入最新版本", "Discard draft and load latest version")}</Button>}
      <form onSubmit={save} className="inline-actions config-save">
        <Button type="submit" className="primary" disabled={busy || conflict || !draft?.changes.size}>
          <Save size={16} aria-hidden />
          {busy ? t("保存中…", "Saving…") : t("保存配置", "Save configuration")}
        </Button>
      </form>
    </section>
  );
}
