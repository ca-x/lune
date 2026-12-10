import { createContext, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowUpRight, Maximize, Minimize, Monitor, PanelsTopLeft, RectangleHorizontal, ZoomIn, ZoomOut } from "lucide-react";
import { useText } from "../preferences";
import { savedValue, storeValue } from "./playback";
import { useWebFullscreen } from "./useWebFullscreen";
import { useScrollMiniPlayer } from "./useScrollMiniPlayer";
import "./cinema.css";

export const FullscreenActions = createContext<ReactNode>(null);
export const TogglePlayerFullscreen = createContext<(() => void) | null>(null);
type Fit = "contain" | "cover" | "fill";
export const PictureFit = createContext<{ fit: Fit; setFit: (fit: Fit) => void }>({ fit: "contain", setFit: () => {} });

type NativeVideo = HTMLVideoElement & {
  webkitDisplayingFullscreen?: boolean;
  webkitEnterFullscreen?: () => void;
  webkitExitFullscreen?: () => void;
};
type LockableOrientation = ScreenOrientation & { lock?: (orientation: "landscape") => Promise<void> };

export default function PlayerStage({ title, heading, overlay, viewModes = false, children }: {
  title: string;
  heading?: ReactNode;
  overlay?: ReactNode;
  viewModes?: boolean;
  children: ReactNode;
}) {
  const t = useText();
  const { stage, webToggle, webFullscreen, toggleWebFullscreen } = useWebFullscreen();
  const [nativeFullscreen, setNativeFullscreen] = useState(false);
  const [fullscreenError, setFullscreenError] = useState(false);
  const [theater, setTheater] = useState(false);
  const [miniOnScroll, setMiniOnScroll] = useState(false);
  const playback = useRef<HTMLDivElement>(null);
  const { floating, returnToVideo } = useScrollMiniPlayer({
    frame: stage, playback, enabled: viewModes && miniOnScroll && !webFullscreen && !nativeFullscreen,
  });
  const [fit, chooseFit] = useState<Fit>(() => {
    const saved = savedValue("lune.videoFit") ?? savedValue("video_object_fit");
    return saved === "cover" || saved === "fill" ? saved : "contain";
  });
  const fillFrame = fit !== "contain";
  const supportsNativeFullscreen = document.fullscreenEnabled || "webkitEnterFullscreen" in HTMLVideoElement.prototype;

  function setFit(value: Fit) {
    chooseFit(value);
    storeValue("lune.videoFit", value);
  }

  useEffect(() => {
    const frame = stage.current;
    function sync() {
      setNativeFullscreen(frame === document.fullscreenElement);
    }
    const began = () => setNativeFullscreen(true);
    const ended = () => setNativeFullscreen(false);
    document.addEventListener("fullscreenchange", sync);
    frame?.addEventListener("webkitbeginfullscreen", began, true);
    frame?.addEventListener("webkitendfullscreen", ended, true);
    return () => {
      document.removeEventListener("fullscreenchange", sync);
      frame?.removeEventListener("webkitbeginfullscreen", began, true);
      frame?.removeEventListener("webkitendfullscreen", ended, true);
    };
  }, [stage]);

  const toggleNativeFullscreen = useCallback(async () => {
    const frame = stage.current;
    if (!frame) return;
    const video = frame.querySelector<NativeVideo>("video");
    setFullscreenError(false);
    try {
      if (document.fullscreenElement === frame) await document.exitFullscreen();
      else if (document.fullscreenEnabled) {
        const wideVideo = !!video && video.videoWidth > video.videoHeight;
        const uprightTouchScreen = matchMedia("(orientation: portrait) and (pointer: coarse)").matches;
        await frame.requestFullscreen();
        if (wideVideo && uprightTouchScreen && document.fullscreenElement === frame) {
          const orientation: LockableOrientation | undefined = screen.orientation;
          // Browsers that support this unlock the orientation when fullscreen ends.
          void orientation?.lock?.("landscape").catch(() => {});
        }
      } else if (video?.webkitDisplayingFullscreen) video.webkitExitFullscreen?.();
      else video?.webkitEnterFullscreen?.();
    } catch {
      setFullscreenError(true);
    }
  }, [stage]);

  const webLabel = t("网页全屏", "Web fullscreen");
  const nativeLabel = t("全屏", "Fullscreen");
  const fillLabel = t("铺满画面", "Fill frame");
  const theaterLabel = t("剧场模式", "Theater mode");
  const miniLabel = t("滚动时小窗播放", "Mini player on scroll");
  const actions = <>
    <button type="button" className="cinema-fill" aria-pressed={fillFrame} aria-label={fillLabel}
      title={fillFrame ? t("适应画面", "Fit frame") : fillLabel} onClick={() => setFit(fillFrame ? "contain" : "cover")}>
      {fillFrame ? <ZoomOut size={18} aria-hidden /> : <ZoomIn size={18} aria-hidden />}
    </button>
    {viewModes && (
      <>
      <button type="button" className="cinema-theater" aria-pressed={theater} aria-label={theaterLabel}
        title={theaterLabel} onClick={() => setTheater(!theater)}>
        <RectangleHorizontal size={18} aria-hidden />
      </button>
      <button type="button" className="cinema-mini-setting" aria-pressed={miniOnScroll} aria-label={miniLabel}
        title={miniLabel} onClick={() => setMiniOnScroll(!miniOnScroll)}>
        <PanelsTopLeft size={18} aria-hidden />
      </button>
      </>
    )}
    <button type="button" ref={webToggle} aria-pressed={webFullscreen} aria-label={webLabel}
      title={webFullscreen ? t("退出网页全屏", "Exit web fullscreen") : webLabel} onClick={toggleWebFullscreen}>
      <Monitor size={18} aria-hidden />
    </button>
    {supportsNativeFullscreen && (
      <button type="button" aria-pressed={nativeFullscreen} aria-label={nativeLabel}
        title={nativeFullscreen ? t("退出全屏", "Exit fullscreen") : nativeLabel} onClick={toggleNativeFullscreen}>
        {nativeFullscreen ? <Minimize size={18} aria-hidden /> : <Maximize size={18} aria-hidden />}
      </button>
    )}
  </>;

  return (
    <div ref={stage} className="cinema-stage" data-web-fullscreen={webFullscreen || undefined} data-picture-fit={fit}
      data-theater={viewModes && theater || undefined}
      role={webFullscreen ? "dialog" : undefined} aria-modal={webFullscreen || undefined}
      aria-label={webFullscreen ? title : undefined}>
      {heading}
      <div ref={playback} className="cinema-playback" data-mini={floating || undefined}>
        <PictureFit.Provider value={{ fit, setFit }}>
          <TogglePlayerFullscreen.Provider value={!webFullscreen && supportsNativeFullscreen ? toggleNativeFullscreen : toggleWebFullscreen}>
            <FullscreenActions.Provider value={actions}>{children}</FullscreenActions.Provider>
          </TogglePlayerFullscreen.Provider>
        </PictureFit.Provider>
        {floating && (
          <button type="button" className="cinema-mini-return" onClick={returnToVideo}
            aria-label={t("返回播放器", "Return to player")} title={t("返回播放器", "Return to player")}>
            <ArrowUpRight size={18} aria-hidden />
          </button>
        )}
        {overlay}
        {fullscreenError && <p className="cinema-fullscreen-error" role="status">
          {t("浏览器未能进入全屏。", "The browser could not enter fullscreen.")}
        </p>}
      </div>
    </div>
  );
}
