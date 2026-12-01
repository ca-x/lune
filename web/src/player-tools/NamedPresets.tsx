import { useState } from "react";
import { client, type Session } from "../api";
import type { Text } from "../PlayerTools";

type Timing = { name: string; intro: number; outro: number };
const validSeconds = (n: unknown) =>
  typeof n === "number" && Number.isFinite(n) && n >= 0 && n <= 86400;
function read(key: string): Timing[] {
  const data: unknown = JSON.parse(localStorage.getItem(key) || "[]");
  if (!Array.isArray(data)) throw new Error("invalid");
  return data
    .filter(
      (p): p is Timing =>
        p &&
        typeof p.name === "string" &&
        p.name.trim().length > 0 &&
        p.name.length <= 60 &&
        validSeconds(p.intro) &&
        validSeconds(p.outro),
    )
    .slice(0, 40);
}
export function NamedPresets({
  intro,
  outro,
  apply,
  t,
}: {
  intro: number;
  outro: number;
  apply: (a: number, b: number) => void;
  t: Text;
}) {
  const username = client.getQueryData<Session>(["/api/session"])?.username;
  const [list, setList] = useState<Timing[]>([]),
    [selected, choose] = useState(""),
    [name, setName] = useState(""),
    [notice, setNotice] = useState("");
  if (!username) return null;
  const key = `lune.skip-presets.v1.${username}`;
  function load() {
    try {
      setList(read(key));
      setNotice("");
    } catch {
      setNotice("storage");
    }
  }
  function change(remove: boolean) {
    try {
      const previous = read(key),
        label = remove ? selected : name.trim();
      if (!label) return;
      const next = previous.filter((p) => p.name !== label);
      if (!remove) {
        if (!validSeconds(intro) || !validSeconds(outro)) {
          setNotice("invalid");
          return;
        }
        if (next.length >= 40) {
          setNotice("limit");
          return;
        }
        next.push({ name: label, intro, outro });
      }
      localStorage.setItem(key, JSON.stringify(next));
      setList(next);
      choose(remove ? "" : label);
      setName("");
      setNotice(remove ? "removed" : "saved");
    } catch {
      setNotice("storage");
    }
  }
  return (
    <details
      className="pt-presets"
      onToggle={(e) => {
        if (e.currentTarget.open) load();
      }}
    >
      <summary>{t("我的预设", "My presets")}</summary>
      <div>
        <p>
          {t(
            "在此设备上保存常用时长，可用于其他影片。",
            "Keep timings on this device to reuse them for other titles.",
          )}
        </p>
        {!!list.length && (
          <div className="pt-row">
            <label>
              {t("已存预设", "Saved presets")}
              <select
                value={selected}
                onChange={(e) => {
                  choose(e.target.value);
                  const timing = list.find((p) => p.name === e.target.value);
                  if (timing) {
                    apply(timing.intro, timing.outro);
                    setNotice("applied");
                  }
                }}
              >
                <option value="">{t("选择预设", "Choose a preset")}</option>
                {list.map((p) => (
                  <option key={p.name} value={p.name}>
                    {p.name} · {p.intro} / {p.outro} {t("秒", "s")}
                  </option>
                ))}
              </select>
            </label>
            {selected && (
              <button type="button" onClick={() => change(true)}>
                {t("删除预设", "Delete preset")}
              </button>
            )}
          </div>
        )}
        <div className="pt-row">
          <label>
            {t("预设名称", "Preset name")}
            <input
              maxLength={60}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <button
            type="button"
            disabled={!name.trim()}
            onClick={() => change(false)}
          >
            {list.some((p) => p.name === name.trim())
              ? t("更新预设", "Update preset")
              : t("存为预设", "Save as preset")}
          </button>
        </div>
        <div role="status">
          {notice === "storage"
            ? t(
                "无法访问此设备的预设存储。",
                "Preset storage is unavailable on this device.",
              )
            : notice === "invalid"
              ? t("请先填写有效的时长。", "Enter valid durations first.")
              : notice === "limit"
                ? t("最多可保存 40 个预设。", "You can keep up to 40 presets.")
                : notice === "removed"
                  ? t("预设已删除。", "Preset deleted.")
                  : notice === "saved"
                    ? t("预设已保存到此设备。", "Preset saved on this device.")
                    : notice === "applied"
                      ? t(
                          "已填入时长，保存设置后即可生效。",
                          "Timings filled in. Save settings to apply them.",
                        )
                      : null}
        </div>
      </div>
    </details>
  );
}
