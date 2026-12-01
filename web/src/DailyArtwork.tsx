import { useEffect, useState } from "react";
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
export function DailyArtwork() {
  const lang = useLang(),
    t = useText();
  const fallback = {
    title: t("地出", "Earthrise"),
    copyright: t(
      "阿波罗八号 · 美国国家航空航天局 · 1968",
      "Apollo 8 · NASA · 1968",
    ),
    link: "https://images.nasa.gov/details/as08-14-2383",
  };
  const { data } = useQuery<Photo>({
    queryKey: ["public-daily-wallpaper", lang],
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
    data?.source === "bing" &&
    new RegExp(`^/api/bing-wallpaper/image/${lang}/[a-f0-9]{64}\\.jpg$`).test(
      data.url,
    )
      ? data
      : undefined;
  const [decoded, setDecoded] = useState("");
  const ready = !!candidate && decoded === candidate.url;
  const caption = ready ? candidate : fallback;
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
          onLoad={async (event) => {
            const img = event.currentTarget;
            try {
              await img.decode();
              if (img.isConnected && img.naturalWidth)
                setDecoded(candidate.url);
            } catch {
              /* Keep the embedded photo and its credit until pixels are available. */
            }
          }}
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
  // A fast authenticated navigation should not briefly flash the photo or request the archive.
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
