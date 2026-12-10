import { useEffect, useRef, useState } from "react";
import { Film, Folder, Music2 } from "lucide-react";
import { useNasMetadata } from "../NasMetadata";
import { useText } from "../preferences";
import type { Item } from "./api";

export default function Poster({ item, scrape, open }: { item: Item; scrape: boolean; open: () => void }) {
  const t = useText();
  const ref = useRef<HTMLButtonElement>(null);
  const [visible, setVisible] = useState(false);
  const [failedImage, setFailedImage] = useState("");
  const folder = item.kind === "folder" && !item.series;
  const Icon = folder ? Folder : item.kind === "audio" ? Music2 : Film;
  useEffect(() => {
    if (!scrape || item.kind === "audio") return;
    const node = ref.current;
    if (!node) return;
    if (typeof IntersectionObserver !== "function") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) {
        setVisible(true);
        observer.disconnect();
      }
    }, { rootMargin: "100px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [item.kind, scrape]);
  const metadataItem = item.series
    ? { ...item, id: item.series.metadataId, kind: "video" as const, metadata: undefined }
    : item;
  const { poster, hit, detail } = useNasMetadata(metadataItem, scrape && visible && item.kind !== "audio", false, true);
  const artwork = item.poster && item.poster !== failedImage ? item.poster : poster;
  const episode = item.series ? "" : item.displayTitle?.match(/ · S\d+E\d+$/)?.[0] || "";
  const matchTitle = detail.data?.title || hit?.title;
  const title = matchTitle ? matchTitle + episode : item.series?.title || item.displayTitle || item.name;
  const year = (detail.data?.date || hit?.year || "").match(/^\d{4}/)?.[0] || item.year;
  const type = folder ? t("文件夹", "Folder") : item.kind === "audio" ? t("音频", "Audio") : t("影片", "Video");
  return (
    <li>
      <button className="nas-poster" ref={ref} type="button" onClick={open} title={item.name}>
        <span className="nas-poster-art" data-kind={item.series ? "series" : item.kind}>
          <Icon size={28} strokeWidth={1.6} aria-hidden />
          {artwork && artwork !== failedImage && (
            <img src={artwork} alt="" loading="lazy" decoding="async" onError={() => setFailedImage(artwork)} />
          )}
        </span>
        <span className="nas-poster-title" dir="auto">{title}</span>
        <span className="nas-file-info">
          {item.series
            ? [year, t(`${item.series.count} 集`, `${item.series.count} episodes`)].filter(Boolean).join(" · ")
            : folder && year ? `${type} · ${year}` : year || type}
        </span>
      </button>
    </li>
  );
}
