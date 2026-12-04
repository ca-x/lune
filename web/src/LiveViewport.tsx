import type { ReactNode } from "react";
import { Maximize, Minimize } from "lucide-react";
import { useText } from "./preferences";
import { useWebFullscreen } from "./player-tools/useWebFullscreen";
import "./live-viewport.css";

export default function LiveViewport({ children }: { children: ReactNode }) {
  const t = useText();
  const { stage, webToggle, webFullscreen, toggleWebFullscreen } = useWebFullscreen();
  const Icon = webFullscreen ? Minimize : Maximize;

  return (
    <div ref={stage} className="live-viewport" data-web-fullscreen={webFullscreen || undefined}
      role={webFullscreen ? "dialog" : undefined} aria-modal={webFullscreen || undefined}
      aria-label={webFullscreen ? t("直播播放", "Live playback") : undefined}>
      {children}
      <button ref={webToggle} type="button" className="text-action live-viewport-toggle" onClick={toggleWebFullscreen}>
        <Icon size={17} aria-hidden="true" />
        {webFullscreen ? t("退出网页全屏", "Exit web fullscreen") : t("网页全屏", "Web fullscreen")}
      </button>
    </div>
  );
}
