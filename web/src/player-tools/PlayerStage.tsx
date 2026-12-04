import { createContext, useEffect, useState, type ReactNode } from "react";
import { Maximize, Minimize, Monitor, ZoomIn, ZoomOut } from "lucide-react";
import { useText } from "../preferences";
import { savedValue, storeValue } from "./playback";
import { useWebFullscreen } from "./useWebFullscreen";
import "./cinema.css";

export const FullscreenActions = createContext<ReactNode>(null);
type Fit = "contain" | "cover" | "fill";
export const PictureFit = createContext<{ fit: Fit; setFit: (fit: Fit) => void }>({ fit: "contain", setFit: () => {} });

type NativeVideo = HTMLVideoElement & { webkitEnterFullscreen?: () => void };
type LockableOrientation = ScreenOrientation & { lock?: (orientation: "landscape") => Promise<void> };

export default function PlayerStage({ title, heading, children }: {
  title: string;
  heading?: ReactNode;
  children: ReactNode;
}) {
  const t = useText();
  const { stage, webToggle, webFullscreen, toggleWebFullscreen } = useWebFullscreen();
  const [nativeFullscreen, setNativeFullscreen] = useState(false);
  const [fullscreenError, setFullscreenError] = useState(false);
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
    function sync() {
      setNativeFullscreen(stage.current === document.fullscreenElement);
    }
    document.addEventListener("fullscreenchange", sync);
    return () => document.removeEventListener("fullscreenchange", sync);
  }, [stage]);

  async function toggleNativeFullscreen() {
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
      } else video?.webkitEnterFullscreen?.();
    } catch {
      setFullscreenError(true);
    }
  }

  const webLabel = t("网页全屏", "Web fullscreen");
  const nativeLabel = t("全屏", "Fullscreen");
  const fillLabel = t("铺满画面", "Fill frame");
  const actions = <>
    <button type="button" className="cinema-fill" aria-pressed={fillFrame} aria-label={fillLabel}
      title={fillFrame ? t("适应画面", "Fit frame") : fillLabel} onClick={() => setFit(fillFrame ? "contain" : "cover")}>
      {fillFrame ? <ZoomOut size={18} aria-hidden /> : <ZoomIn size={18} aria-hidden />}
    </button>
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
      role={webFullscreen ? "dialog" : undefined} aria-modal={webFullscreen || undefined}
      aria-label={webFullscreen ? title : undefined}>
      {heading}
      <div className="cinema-playback">
        <PictureFit.Provider value={{ fit, setFit }}>
          <FullscreenActions.Provider value={actions}>{children}</FullscreenActions.Provider>
        </PictureFit.Provider>
        {fullscreenError && <p className="cinema-fullscreen-error" role="status">
          {t("浏览器未能进入全屏。", "The browser could not enter fullscreen.")}
        </p>}
      </div>
    </div>
  );
}
