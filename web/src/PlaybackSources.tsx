import { useId, useRef, useState } from "react";
import { useIsMutating, useMutation } from "@tanstack/react-query";
import { PluginSourceIcon } from "./PluginSourceIcon";
import { Link } from "react-router-dom";
import { Switch } from "react-aria-components";
import { message } from "./api";
import {
  playbackSourceType,
  setPluginEnabled,
  usePlugins,
  usePluginEnabled,
  type Plugin,
} from "./plugins";
import { useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Empty, Problem } from "./ui";
import PersonalSubscriptions from "./PersonalSubscriptions";
import "./plugins.css";
import "./playback-sources.css";

function SourceRow({ source, selected, readOnly, onSelect, onToggle }: {
  source: Plugin;
  selected: boolean;
  readOnly: boolean;
  onSelect: (selected: boolean) => void;
  onToggle: (enabled: boolean) => void;
}) {
  const id = useId();
  const t = useText();
  return (
    <li className="plugin-row playback-source-row">
      <label className="playback-source-select">
        <input
          type="checkbox"
          checked={selected}
          disabled={readOnly}
          onChange={(event) => onSelect(event.target.checked)}
          aria-labelledby={`${id}-select ${id}-name ${id}-type`}
        />
        <span id={`${id}-select`} className="sr-only">{t("选择", "Select")}</span>
      </label>
      <Switch
        className="plugin-toggle"
        name={source.id}
        isSelected={source.enabled}
        isReadOnly={readOnly}
        onChange={onToggle}
        aria-labelledby={`${id}-name`}
        aria-describedby={`${id}-type`}
      >
        <span className="plugin-label">
          <span id={`${id}-name`}>{source.name || source.id.split(":")[1]}{source.providerPlugin && <PluginSourceIcon />}</span>
          <small id={`${id}-type`}>{playbackSourceType(source.id)}{source.adult && ` · ${t("成人内容", "Adult content")}`}</small>
        </span>
        <span className="plugin-switch" aria-hidden="true"><i /></span>
      </Switch>
    </li>
  );
}

export function SourcePreferences({ kind = "playback", standalone = false }: { kind?: "playback" | "iptv"; standalone?: boolean }) {
  const t = useText();
  const { list, user } = usePlugins();
  const contentSubscriptions = usePluginEnabled("content-source");
  const [selection, setSelection] = useState<ReadonlySet<string>>(new Set());
  const saving = useRef(false);
  const mutationKey = ["source-preferences", kind, user];
  const busy = useIsMutating({ mutationKey, exact: true }) > 0;
  const mutation = useMutation({
    mutationKey,
    networkMode: "always",
    retry: false,
    mutationFn: async ({ sources, enabled }: { sources: Plugin[]; enabled: boolean }) => {
      let confirmed = 0;
      for (const source of sources) {
        try {
          await setPluginEnabled(user, source.id, enabled);
          confirmed += 1;
        } catch (error) {
          // A lost response can hide a committed update. Stop and let the catalog refresh.
          return { confirmed, failed: { source: source.name || source.id, error } };
        }
      }
      return { confirmed };
    },
    onSettled: () => { saving.current = false; },
  });
  const sources = list.data?.plugins.filter(({ id }) =>
    kind === "iptv" ? id.startsWith("iptv:") : id.startsWith("cms:") || id.startsWith("emby:"),
  ) ?? [];
  const selected = sources.filter((source) => selection.has(source.id));
  function save(rows: Plugin[], enabled: boolean) {
    if (busy || saving.current) return;
    const changes = rows.filter((source) => source.enabled !== enabled);
    if (!changes.length) return;
    saving.current = true;
    mutation.mutate({ sources: changes, enabled });
  }
  const outcome = mutation.data;
  const failed = outcome?.failed;
  return (
    <>
    {kind === "playback" && <PersonalSubscriptions key={user} />}
    {kind === "playback" && contentSubscriptions && <Link className="secondary" to="/content-source">{t("管理小果视频源订阅", "Manage Xiaoguo subscriptions")}</Link>}
    <section className="admin-section playback-preferences">
      <header>
        {(!standalone || kind === "iptv") && <h2>{kind === "iptv" ? t("当前账号的直播源", "Live TV sources for this account") : t("我的播放源", "My playback sources")}</h2>}
        <p>{t("更改只影响当前账号。", "Changes apply to this account.")}</p>
      </header>
      {list.isPending ? (
        <ListSkeleton count={4} label={kind === "iptv" ? t("正在读取直播源…", "Loading live TV sources…") : t("正在读取播放源…", "Loading playback sources…")} />
      ) : list.isError ? (
        <Problem retry={list.refetch}>{message(list.error)}</Problem>
      ) : !sources.length ? (
        <Empty figure={kind === "iptv" ? "live" : "sources"} title={kind === "iptv" ? t("暂无可配置的直播源", "No live TV sources available") : t("暂无可配置的播放源", "No playback sources available")} />
      ) : (
        <>
          <div className="playback-bulk">
            <div className="playback-bulk-selection">
              <Button className="secondary" disabled={busy || selected.length === sources.length}
                onPress={() => setSelection(new Set(sources.map((source) => source.id)))}>
                {t("全选", "Select all")}
              </Button>
              <Button className="secondary" disabled={busy || !selected.length} onPress={() => setSelection(new Set())}>
                {t("清除选择", "Clear selection")}
              </Button>
              <small aria-live="polite">{t(`已选 ${selected.length} 项`, `${selected.length} selected`)}</small>
            </div>
            <div className="playback-bulk-actions">
              <Button className="secondary" disabled={busy || !selected.some((source) => !source.enabled)} onPress={() => save(selected, true)}>
                {t("启用所选", "Enable selected")}
              </Button>
              <Button className="secondary" disabled={busy || !selected.some((source) => source.enabled)} onPress={() => save(selected, false)}>
                {t("停用所选", "Disable selected")}
              </Button>
            </div>
          </div>
          <p className="playback-bulk-status" role="status">
            {busy ? t("正在保存…", "Saving…") : outcome && !failed ? (
              t(`已保存 ${outcome.confirmed} 项更改。`, `Saved ${outcome.confirmed} ${outcome.confirmed === 1 ? "change" : "changes"}.`)
            ) : ""}
          </p>
          {failed && (
            <Problem>
              {t(
                `已保存 ${outcome.confirmed} 项。无法确认「${failed.source}」的更改，后续项目未提交。`,
                `Saved ${outcome.confirmed}. Could not confirm the change for “${failed.source}”. No further changes were submitted.`,
              )} {message(failed.error)}
            </Problem>
          )}
          <ul className="playback-source-list">
            {sources.map((source) => (
              <SourceRow
                key={source.id}
                source={source}
                selected={selection.has(source.id)}
                readOnly={busy}
                onSelect={(checked) => setSelection((old) => {
                  const next = new Set(old);
                  if (checked) next.add(source.id);
                  else next.delete(source.id);
                  return next;
                })}
                onToggle={(enabled) => save([source], enabled)}
              />
            ))}
          </ul>
        </>
      )}
    </section>
    </>
  );
}

export default function PlaybackSources({ kind = "playback" }: { kind?: "playback" | "iptv" }) {
  const t = useText();
  return (
    <div className="identity-admin">
      <header className="page-intro"><h1>{kind === "iptv" ? t("直播源", "Live TV sources") : t("我的播放源", "My playback sources")}</h1></header>
      <SourcePreferences kind={kind} standalone />
    </div>
  );
}
