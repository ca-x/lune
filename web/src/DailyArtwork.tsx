import { useEffect, useState } from "react";
import MediaSteps from "./MediaSteps";
import { useQuery } from "@tanstack/react-query";
import { useLang, useText } from "./preferences";
import { Waiting } from "./ui";
import "./daily-artwork.css";

type Photo = {
  source: "local" | "bing";
  url: string;
  title: string;
  copyright: string;
  link: string;
};
const loginArtworkKey = "lune.loginBingWallpaper";
let loginArtwork = false;

function savedLoginArtwork() {
  try {
    return window.localStorage.getItem(loginArtworkKey) === "true";
  } catch {
    return loginArtwork;
  }
}

export function useLoginArtwork() {
  const [enabled, setEnabled] = useState(savedLoginArtwork);
  useEffect(() => {
    function sync(event: StorageEvent) {
      if (event.key === loginArtworkKey || event.key === null)
        setEnabled(savedLoginArtwork());
    }
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);
  return enabled;
}

export function useRememberLoginArtwork(enabled: boolean | undefined) {
  useEffect(() => {
    if (enabled === undefined) return;
    loginArtwork = enabled;
    try {
      if (enabled) window.localStorage.setItem(loginArtworkKey, "true");
      else window.localStorage.removeItem(loginArtworkKey);
    } catch {
      /* The setting still applies during this navigation. */
    }
  }, [enabled]);
}

function useDailyPhotos(enabled: boolean) {
  const lang = useLang();
  const { data } = useQuery<Photo & { photos?: Photo[] }>({
    queryKey: ["public-daily-wallpaper", lang],
    enabled,
    queryFn: async ({ signal }) => {
      const res = await fetch(`/api/bing-wallpaper?lang=${lang}`, {
        signal,
        credentials: "omit",
      });
      if (!res.ok) throw Error("wallpaper unavailable");
      return res.json();
    },
    retry: false,
    staleTime: (query) => query.state.data?.source === "bing" ? 300_000 : 180_000,
    refetchInterval: 300_000,
  });
  const pattern = new RegExp(`^/api/bing-wallpaper/image/${lang}/[a-f0-9]{64}\\.jpg$`);
  const photos = enabled && data ? (data.photos ?? [data]).filter(
    (entry) => entry.source === "bing" && pattern.test(entry.url),
  ) : [];
  const [selection, setSelection] = useState("");
  const index = Math.max(0, photos.findIndex((entry) => entry.url === selection));
  const requested = photos[index];
  const [display, setDisplay] = useState<{ current: Photo; prior?: Photo }>();
  const [failed, setFailed] = useState("");
  const current = enabled && display && pattern.test(display.current.url) ? display.current : undefined;
  const prior = current && display?.prior && pattern.test(display.prior.url) ? display.prior : undefined;
  useEffect(() => {
    if (!requested || requested.url === current?.url) return;
    let obsolete = false;
    const image = new Image();
    image.fetchPriority = "low";
    image.src = requested.url;
    void image.decode().then(
      () => {
        if (!obsolete) setDisplay({ current: requested, prior: current });
      },
      () => {
        if (!obsolete) setFailed(requested.url);
      },
    );
    return () => { obsolete = true; };
  }, [current, requested]);
  function move(offset: number) {
    const next = photos[index + offset];
    if (!next) return;
    setFailed("");
    setSelection(next.url);
  }
  return { current, prior, count: photos.length, index, move,
    loading: !!requested && requested.url !== current?.url && failed !== requested.url,
    failure: !!requested && requested.url !== current?.url && failed === requested.url,
  };
}

export function DailyArtwork({ bing = false }: { bing?: boolean }) {
  const t = useText();
  const fallback = {
    title: t("地出", "Earthrise"),
    copyright: t(
      "阿波罗八号 · 美国国家航空航天局 · 1968",
      "Apollo 8 · NASA · 1968",
    ),
    link: "https://images.nasa.gov/details/as08-14-2383",
  };
  const { current, prior, count, index, move, loading, failure } = useDailyPhotos(bing);
  const caption = current ?? fallback;
  return (
    <figure
      className="moon-photo daily-art"
      data-photo={current ? "bing" : "earthrise"}
    >
      <img
        className="daily-fallback"
        src="/earthrise.webp"
        width="1200"
        height="1200"
        alt={
          current
            ? ""
            : t(
                "地球从月球地平线上升起",
                "Earth rising above the lunar horizon",
              )
        }
        fetchPriority="high"
      />
      {[prior, current].map((photo) => photo && (
        <img
          key={photo.url}
          className={photo === current ? "daily-bing daily-bing-current" : "daily-bing"}
          src={photo.url}
          alt=""
          width="1366"
          height="768"
          decoding="async"
          fetchPriority="low"
        />
      ))}
      {count > 0 && (
        <MediaSteps onImage label={t("切换必应壁纸", "Browse Bing wallpapers")}
          labels={[t("上一张", "Previous photo"), t("下一张", "Next photo")]}
          previous={index > 0} next={index < count - 1} move={move} />
      )}
      <span className={failure ? "daily-art-error" : "sr-only"} role="status">
        {failure ? t("无法加载这张壁纸。", "Could not load this wallpaper.") : loading ? "" : current?.title}
      </span>
      <figcaption>
        <strong>{caption.title}</strong>
        <a href={caption.link} target="_blank" rel="noreferrer">
          {caption.copyright}
        </a>
      </figcaption>
    </figure>
  );
}

export function Startup() {
  // Keep fast startup transitions free of image flashes.
  const [show, setShow] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setShow(true), 200);
    return () => clearTimeout(timer);
  }, []);
  return show ? (
    <main className="startup">
      <DailyArtwork />
      <Waiting prominent />
    </main>
  ) : (
    <Waiting />
  );
}
