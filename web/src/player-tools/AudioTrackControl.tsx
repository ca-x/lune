import { Headphones } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useText } from "../preferences";
import type { ArtControls } from "./ArtMedia";
import { audioChoices, selectAudio, watchMediaChoices, type PlayerAudioTracks } from "./mediaChoices";
import "./audio-track-control.css";

export function AudioTrackControl({ controls, fallback }: { controls: ArtControls; fallback?: PlayerAudioTracks }) {
  const t = useText();
  const id = useId();
  const video = controls.art.video;
  const [native, setNative] = useState(() => audioChoices(video));
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLElement>(null);
  const field = useRef<HTMLSelectElement>(null);
  const close = () => {
    setOpen(false);
    trigger.current?.focus({ preventScroll: true });
  };
  useEffect(() => watchMediaChoices(video, () => setNative(audioChoices(video))), [video]);
  const tracks = native.labels.length > 1 ? {
    options: native.labels.map((label, index) => ({ id: String(index), label: label || t(`音轨 ${index + 1}`, `Track ${index + 1}`) })),
    selected: String(native.selected),
    select: (value: string) => {
      selectAudio(video, Number(value));
      setNative(audioChoices(video));
    },
  } satisfies PlayerAudioTracks : fallback;
  const visible = !!tracks && tracks.options.length > 1;
  const expanded = open && visible;
  useEffect(() => {
    if (!expanded) return;
    const player = controls.art.template.$player;
    const doc = player.ownerDocument;
    field.current?.focus({ preventScroll: true });
    function outside(event: Event) {
      if (!(event.target instanceof Node)) return;
      if (trigger.current?.contains(event.target) || panel.current?.contains(event.target)) return;
      setOpen(false);
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      close();
    }
    const locked = (lock: boolean) => { if (lock) setOpen(false); };
    const reset = () => setOpen(false);
    doc.addEventListener("pointerdown", outside, true);
    doc.addEventListener("focusin", outside);
    doc.addEventListener("keydown", escape, true);
    video.addEventListener("emptied", reset);
    controls.art.on("lock", locked);
    return () => {
      doc.removeEventListener("pointerdown", outside, true);
      doc.removeEventListener("focusin", outside);
      doc.removeEventListener("keydown", escape, true);
      video.removeEventListener("emptied", reset);
      controls.art.off("lock", locked);
    };
  }, [controls, expanded, video]);

  if (!visible) return null;
  const label = t("音轨", "Audio track");
  return (
    <>
      <button type="button" ref={trigger} aria-label={label} title={label} aria-expanded={expanded} aria-controls={id}
        onClick={() => {
          if (expanded) close();
          else if (!controls.art.isLock) {
            controls.art.template.$player.dispatchEvent(new Event("lune-audio-open"));
            setOpen(true);
          }
        }}>
        <Headphones size={18} aria-hidden />
      </button>
      {createPortal(
        <section className="art-lune-audio-panel" id={id} ref={panel} aria-labelledby={`${id}-label`} hidden={!expanded}
          onClick={(event) => event.stopPropagation()}>
          <label id={`${id}-label`} htmlFor={`${id}-field`}>{label}</label>
          <select id={`${id}-field`} ref={field} value={tracks.selected} onChange={(event) => tracks.select(event.target.value)}>
            {!tracks.options.some((option) => option.id === tracks.selected) && <option value={tracks.selected} disabled>{t("自动", "Automatic")}</option>}
            {tracks.options.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
          </select>
          <span role="status" className="art-lune-audio-status">{tracks.status}</span>
        </section>, controls.panel,
      )}
    </>
  );
}
