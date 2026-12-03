import { useId, useState, type FormEvent } from "react";
import { useMutation } from "@tanstack/react-query";
import { ApiError } from "./api";
import { useText } from "./preferences";
import { Problem } from "./ui";
import {
  resourceEngineName,
  saveResourceSearchSettings,
  type ResourceSearchConfig,
  type ResourceSearchSelection,
} from "./useResourceSearchSettings";

export default function ResourceSearchSettings({ user, config, saving, blocked }: {
  user: string;
  config: ResourceSearchConfig;
  saving: boolean;
  blocked: boolean;
}) {
  const t = useText();
  const ageHelp = useId();
  const engineHelp = useId();
  const [draft, setDraft] = useState<ResourceSearchSelection>();
  const save = useMutation({
    mutationFn: (selection: ResourceSearchSelection) => saveResourceSearchSettings(user, selection),
    networkMode: "always",
    onSuccess: () => setDraft(undefined),
    onError: (error) => {
      if (error instanceof ApiError && (error.status === 412 || error.status === 403)) setDraft(undefined);
    },
  });
  const changedElsewhere = !!draft && draft.revision !== config.revision;
  const selection = draft && !changedElsewhere ? draft : config;
  const selected = new Set(selection.selectedEngines);
  const dirty = selection.adultConfirmed !== config.adultConfirmed ||
    selected.size !== config.selectedEngines.length ||
    config.selectedEngines.some((id) => !selected.has(id));
  const disabled = blocked || saving || save.isPending;

  function edit(adultConfirmed: boolean, selectedEngines: string[]) {
    save.reset();
    setDraft({ adultConfirmed, selectedEngines, revision: config.revision });
  }

  function changeAge(adultConfirmed: boolean) {
    const selectedEngines = adultConfirmed ? selection.selectedEngines : config.engines
      .filter((engine) => !engine.adult && selected.has(engine.id))
      .map((engine) => engine.id);
    edit(adultConfirmed, selectedEngines);
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (disabled || !dirty) return;
    const { adultConfirmed, revision } = selection;
    save.mutate({ adultConfirmed, revision, selectedEngines: config.engines
      .filter((engine) => selected.has(engine.id) && (adultConfirmed || !engine.adult))
      .map((engine) => engine.id) });
  }

  const conflict = t(
    "搜索设置已更新。请核对当前选择后再保存。",
    "Search settings have changed. Review the current selection before saving.",
  );
  const errorStatus = save.error instanceof ApiError ? save.error.status : undefined;
  let status = "";
  if (save.isPending) status = t("正在保存搜索设置…", "Saving search settings…");
  else if (saving) status = t("正在同步搜索设置…", "Syncing search settings…");
  else if (changedElsewhere) status = conflict;
  else if (save.isSuccess) status = t("搜索设置已保存。", "Search settings saved.");
  else if (dirty && !save.isError) status = t("有未保存的更改。", "You have unsaved changes.");

  return (
    <form className="resource-settings" aria-label={t("资源搜索设置", "Resource search settings")} onSubmit={submit}>
      <section className="resource-settings-age">
        <h2>{t("年龄确认", "Age confirmation")}</h2>
        <label className="resource-check">
          <input type="checkbox" name="adultConfirmed" checked={selection.adultConfirmed} disabled={disabled}
            aria-describedby={ageHelp} onChange={(event) => changeAge(event.currentTarget.checked)} />
          <span>{t("我已经满了18岁", "I am 18 or older")}</span>
        </label>
        <p id={ageHelp}>
          {t(
            "此确认仅对当前账号生效。取消确认并保存后，所选成人引擎也会移除。",
            "This confirmation applies to your account. Clearing it and saving also removes any selected adult engines.",
          )}
        </p>
      </section>
      <fieldset className="resource-engines" aria-describedby={engineHelp}>
        <legend>{t("搜索引擎", "Search engines")}</legend>
        <p id={engineHelp}>{t("搜索只使用已勾选且可用的引擎。", "Search uses the engines you select when they are available.")}</p>
        {config.engines.map((engine, index) => {
          const ageLocked = engine.adult && !selection.adultConfirmed;
          const detail = [
            engine.adult && t("成人", "Adult"),
            !engine.available ? t("暂不可用", "Unavailable")
              : ageLocked && t("请先确认年龄", "Confirm your age"),
          ].filter(Boolean).join(" · ");
          const detailId = `${engineHelp}-${index}`;
          return (
            <div className="resource-engine" key={engine.id}>
              <label className="resource-check">
                <input type="checkbox" name="selectedEngines" value={engine.id} checked={!ageLocked && selected.has(engine.id)}
                  disabled={disabled || !engine.available || ageLocked} aria-describedby={detail ? detailId : undefined}
                  onChange={(event) => edit(selection.adultConfirmed, event.currentTarget.checked
                    ? [...selected, engine.id] : [...selected].filter((id) => id !== engine.id))} />
                <span dir="auto">{resourceEngineName(engine, t)}</span>
              </label>
              {detail && <small id={detailId}>{detail}</small>}
            </div>
          );
        })}
      </fieldset>
      <div className="resource-settings-actions">
        <button className="primary" type="submit" disabled={disabled || !dirty}>
          {t("保存设置", "Save settings")}
        </button>
        <small role="status">{status}</small>
      </div>
      {save.isError && (
        <Problem>
          {errorStatus === 412 ? conflict
            : errorStatus === 403 ? t("请先确认已满18岁，再选择成人引擎。", "Confirm that you are 18 or older before selecting adult engines.")
              : t("无法保存搜索设置。请重试。", "Could not save search settings. Try again.")}
        </Problem>
      )}
    </form>
  );
}
