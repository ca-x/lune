import { useEffect, useState } from "react";
import type Artplayer from "artplayer";
import { api, query } from "../api";
import { NamedPresets } from "./NamedPresets";
import { PlaybackChapters } from "./PlaybackChapters";
import {
  autoSkip,
  makeSegments,
  normalizePreset,
  type Preset,
} from "./skipping";
import type { PlayerToolsProps, Text } from "../PlayerTools";

type Scope = "series" | "episode";
type Saved = { series: Preset | null; episode: Preset | null };
export function SkipPanel({
  video,
  source,
  id,
  title,
  episode,
  art,
  t,
  open,
}: PlayerToolsProps & { art: Artplayer; t: Text; open: boolean }) {
  const [saved, setSaved] = useState<Saved>(),
    [revision, refresh] = useState(0);
  const [scope, setScope] = useState<Scope>("series"),
    [intro, setIntro] = useState("0"),
    [outro, setOutro] = useState("0"),
    [autoIntro, setAutoIntro] = useState(true),
    [autoOutro, setAutoOutro] = useState(true);
  const [canMark, setCanMark] = useState(false);
  const [busy, setBusy] = useState(false),
    [notice, setNotice] = useState("");
  const key = `${source}+${id}`,
    episodeId = JSON.stringify([id, episode]);
  const endpoint = query("/api/episode-skip-config", { source, id: episodeId });
  useEffect(() => {
    const controller = new AbortController(),
      signal = controller.signal;
    async function load() {
      setNotice("");
      const [base, override] = await Promise.all([
        api<{ config?: unknown } | null>("/api/skipconfigs", {
          method: "POST",
          body: JSON.stringify({ action: "get", key }),
          signal,
        }),
        api<unknown>(endpoint, { signal }),
      ]);
      // Earlier LunaTV clients also stored title-wide settings in the episode collection.
      const series =
        normalizePreset(base?.config) ??
        normalizePreset(
          await api<unknown>(
            query("/api/episode-skip-config", { source, id }),
            { signal },
          ),
        );
      if (!signal.aborted)
        setSaved({ series, episode: normalizePreset(override) });
    }
    void load().catch(() => {
      if (!signal.aborted) setNotice("load");
    });
    return () => controller.abort();
  }, [key, endpoint, revision, source, id]);
  const active = saved?.episode ?? saved?.series;
  useEffect(() => {
    if (!video) return;
    const update = () => setCanMark(Number.isFinite(video.duration) && video.duration > 0);
    for (const event of ["durationchange", "emptied"]) video.addEventListener(event, update);
    update();
    return () => {
      for (const event of ["durationchange", "emptied"]) video.removeEventListener(event, update);
    };
  }, [video]);
  useEffect(
    () =>
      video && active?.segments?.length
        ? autoSkip(video, active.segments)
        : undefined,
    [video, active],
  );
  const selected = scope === "episode" ? active : saved?.series;
  useEffect(() => {
    const opening = selected?.segments.find((s) => s.type === "opening");
    const ending = selected?.segments.find((s) => s.type === "ending");
    setAutoIntro(opening?.autoSkip !== false);
    setAutoOutro(ending?.autoSkip !== false);
    setIntro(String(opening ? Math.round(opening.end - opening.start) : 0));
    setOutro(
      String(
        ending
          ? Math.round(ending.remainingTime ?? ending.end - ending.start)
          : 0,
      ),
    );
  }, [selected, scope]);
  async function save(inherit = false) {
    setBusy(true);
    setNotice("");
    try {
      const config = inherit
        ? null
        : {
            source,
            id,
            title,
            segments: makeSegments(
              Number(intro),
              Number(outro),
              video?.duration || 0,
            ).map((segment) => (segment.type === "opening" ? autoIntro : autoOutro)
              ? segment : { ...segment, autoSkip: false }),
            updated_time: Date.now(),
          };
      if (scope === "series")
        await api("/api/skipconfigs", {
          method: "POST",
          body: JSON.stringify({ action: "set", key, config }),
        });
      else if (config)
        await api("/api/episode-skip-config", {
          method: "POST",
          body: JSON.stringify({ source, id: episodeId, config }),
        });
      else await api(endpoint, { method: "DELETE" });
      setSaved((prev) => prev && { ...prev, [scope]: config });
      setNotice("saved");
    } catch (e) {
      setNotice(
        e instanceof Error && e.message === "interval" ? "interval" : "failed",
      );
    } finally {
      setBusy(false);
    }
  }
  const chapters = active?.segments.length
    ? <PlaybackChapters art={art} segments={active.segments} t={t} /> : null;
  if (!open) return chapters;
  return (
    <>
    {chapters}
    <div className="pt-body">
      <section className="pt-group" aria-label={t("应用范围", "Apply to")}>
        <h3 className="pt-group-title">{t("应用范围", "Apply to")}</h3>
        <div className="pt-fields">
          <label>
            <span className="sr-only">{t("应用范围", "Apply to")}</span>
            <select
              disabled={busy}
              value={scope}
              onChange={(e) => {
                setScope(e.target.value as Scope);
                setNotice("");
              }}
            >
              <option value="series">{t("全剧", "Entire series")}</option>
              <option value="episode">
                {t(`仅第 ${episode} 集`, `Episode ${episode} only`)}
              </option>
            </select>
          </label>
          {saved && (
            <p className="pt-hint">
              {saved.episode
                ? t("本集使用独立设置。", "This episode has its own settings.")
                : t("本集沿用全剧设置。", "This episode follows the series settings.")}
            </p>
          )}
        </div>
      </section>
      {saved && (
        <>
          <section className="pt-group" aria-label={t("跳过时长", "Skip durations")}>
          <h3 className="pt-group-title">{t("跳过时长", "Skip durations")}</h3>
          <fieldset disabled={busy} className="pt-fields">
            <legend className="sr-only">{t("跳过时长", "Skip durations")}</legend>
            <div className="pt-skip-durations">
              <label>
                {t("片头（秒）", "Intro (seconds)")}
                <input
                  type="number"
                  min="0"
                  max="86400"
                  value={intro}
                  onChange={(e) => setIntro(e.target.value)}
                />
              </label>
              <label>
                {t("片尾（秒）", "Outro (seconds)")}
                <input
                  type="number"
                  min="0"
                  max="86400"
                  value={outro}
                  onChange={(e) => setOutro(e.target.value)}
                />
              </label>
            </div>
            {canMark && (
              <div className="pt-row">
                <button type="button" onClick={() => { if (video) setIntro(String(Math.floor(video.currentTime))); }}>
                  {t("标记片头结束", "Mark intro end")}
                </button>
                <button type="button" onClick={() => { if (video) setOutro(String(Math.floor(video.duration - video.currentTime))); }}>
                  {t("标记片尾开始", "Mark outro start")}
                </button>
              </div>
            )}
            <label className="pt-check">
              <input type="checkbox" checked={autoIntro} disabled={!Number(intro)}
                onChange={(event) => setAutoIntro(event.target.checked)} />
              {t("自动跳过片头", "Skip intro automatically")}
            </label>
            <label className="pt-check">
              <input type="checkbox" checked={autoOutro} disabled={!Number(outro)}
                onChange={(event) => setAutoOutro(event.target.checked)} />
              {t("自动跳过片尾", "Skip outro automatically")}
            </label>
            <div className="pt-row">
              <span className="pt-hint">{t("预设", "Presets")}</span>
              {[
                [0, 0],
                [60, 60],
                [90, 90],
              ].map(([a, b]) => (
                <button
                  type="button"
                  key={a}
                  onClick={() => {
                    setIntro(String(a));
                    setOutro(String(b));
                    setNotice("");
                  }}
                >
                  {a ? `${a} / ${b} ${t("秒", "s")}` : t("关闭", "Off")}
                </button>
              ))}
            </div>
            <NamedPresets
              intro={Number(intro)}
              outro={Number(outro)}
              t={t}
              apply={(a, b) => {
                setIntro(String(a));
                setOutro(String(b));
                setNotice("");
              }}
            />
          </fieldset>
          </section>
          <section className="pt-group" aria-label={t("保存", "Save")}>
          <p className="pt-hint">
            {t(
              "保存后会用以上时长替换所选范围的片段。填 0 可保留片头或片尾。",
              "Saving replaces the segments in this scope. Enter 0 to keep the intro or outro.",
            )}
          </p>
          <div className="pt-row">
            <button
              className="pt-primary"
              disabled={busy}
              onClick={() => void save()}
            >
              {t("保存设置", "Save settings")}
            </button>
            {scope === "episode" && saved.episode && (
              <button disabled={busy} onClick={() => void save(true)}>
                {t("恢复全剧设置", "Use series settings")}
              </button>
            )}
          </div>
          </section>
        </>
      )}
      <div role="status">
        {notice === "load" ? (
          <>
            {t("未能读取跳过设置。", "Skip settings could not be loaded.")}{" "}
            <button onClick={() => refresh((r) => r + 1)}>
              {t("重试", "Retry")}
            </button>
          </>
        ) : notice === "saved" ? (
          t("设置已保存。", "Settings saved.")
        ) : notice === "failed" ? (
          t("保存失败，请重试。", "Could not save. Please try again.")
        ) : notice === "interval" ? (
          t(
            "请输入有效秒数，片头和片尾总时长须短于视频。",
            "Enter valid durations shorter than the episode in total.",
          )
        ) : !saved ? (
          t("正在读取设置…", "Loading settings…")
        ) : null}
      </div>
    </div>
    </>
  );
}
