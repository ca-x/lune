import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { Lock, Unlock } from "lucide-react";
import type Artplayer from "artplayer";
import { useText } from "../preferences";
import { isPlayerFullscreen, observePlayerFullscreen } from "./fullscreenSurface";
import "./screen-lock.css";

function setPlayerLock(art: Artplayer, locked: boolean) {
  if (art.isDestroy || art.isLock === locked) return;
  // Keep ArtPlayer's built-in input guards and its lock event in sync.
  Object.assign(art, { isLock: locked });
  art.template.$player.classList.toggle("art-lock-on", locked);
  art.emit("lock", locked);
}

export function ScreenLock({ art }: { art: Artplayer }) {
  const t = useText();
  const { video, template: { $player: player } } = art;
  const [fullscreen, setFullscreen] = useState(() => isPlayerFullscreen(player));
  const [locked, setLocked] = useState(false);

  useEffect(() => {
    function reset() {
      setPlayerLock(art, false);
      setLocked(false);
    }
    const release = observePlayerFullscreen(player, (active) => {
      setFullscreen(active);
      if (!active) reset();
    });
    const events = ["loadstart", "emptied"];
    for (const event of events) video.addEventListener(event, reset);
    return () => {
      release();
      for (const event of events) video.removeEventListener(event, reset);
      setPlayerLock(art, false);
    };
  }, [art, player, video]);

  if (!fullscreen) return null;
  const label = locked ? t("解锁播放控件", "Unlock playback controls") : t("锁定播放控件", "Lock playback controls");
  return createPortal(
    <button type="button" className="art-lune-screen-lock" aria-label={label} title={label} onClick={() => {
      const next = !art.isLock;
      setPlayerLock(art, next);
      setLocked(next);
    }}>
      {locked ? <Lock size={18} aria-hidden /> : <Unlock size={18} aria-hidden />}
    </button>, player,
  );
}
