import { useEffect, useState, type SyntheticEvent } from "react";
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

function useDailyPhoto(enabled: boolean) {
  const lang = useLang();
  const { data } = useQuery<Photo>({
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
    staleTime: (query) =>
      query.state.data?.source === "bing" ? 300_000 : 180_000,
    refetchInterval: 300_000,
  });
  const candidate =
    enabled &&
    data?.source === "bing" &&
    new RegExp(`^/api/bing-wallpaper/image/${lang}/[a-f0-9]{64}\\.jpg$`).test(
      data.url,
    )
      ? data
      : undefined;
  const [decoded, setDecoded] = useState("");
  async function onLoad(event: SyntheticEvent<HTMLImageElement>) {
    const img = event.currentTarget;
    try {
      await img.decode();
      if (img.isConnected && img.naturalWidth && candidate)
        setDecoded(candidate.url);
    } catch {
      /* Keep the fallback until the image decodes. */
    }
  }
  return { candidate, ready: candidate?.url === decoded, onLoad };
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
  const { candidate, ready, onLoad } = useDailyPhoto(bing);
  const caption = ready && candidate ? candidate : fallback;
  return (
    <figure
      className="moon-photo daily-art"
      data-photo={ready ? "bing" : "earthrise"}
    >
      <img
        className="daily-fallback"
        src="/earthrise.webp"
        width="1200"
        height="1200"
        alt={
          ready
            ? ""
            : t(
                "地球从月球地平线上升起",
                "Earth rising above the lunar horizon",
              )
        }
        fetchPriority="high"
      />
      {candidate && (
        <img
          key={candidate.url}
          className="daily-bing"
          src={candidate.url}
          alt={ready ? candidate.title : ""}
          width="1366"
          height="768"
          decoding="async"
          fetchPriority="low"
          onLoad={onLoad}
        />
      )}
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
      <Waiting />
    </main>
  ) : (
    <Waiting />
  );
}
