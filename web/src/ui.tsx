import { useEnabledSourceKeys, usePluginEnabled } from "./plugins";
import type { Catalogue } from "./providerRoutes";
import { useProviderPoster } from "./useProviderPoster";
import { useTabListLimit } from "./TabProgress";
import { useState, type ReactNode, type ComponentProps } from "react";
import { Link } from "react-router-dom";
import { Button as AriaButton, Input } from "react-aria-components";
import {
  ArrowRight,
  Clapperboard,
  CircleAlert,
  GalleryHorizontalEnd,
  Play,
} from "lucide-react";
import { filmLink, safeMedia, type Film } from "./api";
import { useLang, useText } from "./preferences";
import { useViewPreferences } from "./viewPreferences";
import { localizedSiteName, retranslateKnownMessage } from "./messages";
import LoadingMascot from "./LoadingMascot";
import HairlineFigure, { type HairlineScene } from "./HairlineFigure";
export function Button({
  disabled,
  ...props
}: Omit<ComponentProps<typeof AriaButton>, "isDisabled"> & {
  disabled?: boolean;
}) {
  return <AriaButton {...props} isDisabled={disabled} />;
}
export const TextInput = Input;
export function Brand({ name }: { name?: string }) {
  const lang = useLang();
  return (
    <span className="brand">
      <img src="/lune.webp" alt="" width="40" height="40" />
      <span>{localizedSiteName(name, lang)}</span>
    </span>
  );
}
export function Waiting({ children, prominent }: { children?: ReactNode; prominent?: boolean }) {
  const t = useText();
  return (
    <div className="notice waiting" role="status">
      <LoadingMascot size={prominent ? "medium" : "small"} />
      {children || t("正在加载…", "Loading…")}
    </div>
  );
}
export function Problem({
  children,
  retry,
}: {
  children: ReactNode;
  retry?: () => void;
}) {
  const t = useText();
  return (
    <div className="notice problem" role="alert">
      <CircleAlert size={18} />
      <span>
        {typeof children === "string"
          ? retranslateKnownMessage(children)
          : children}
      </span>
      {retry && (
        <button type="button" className="text-action" onClick={retry}>
          {t("重试", "Retry")}
        </button>
      )}
    </div>
  );
}
export function Empty({
  title,
  hint,
  action,
  figure = "library",
}: {
  title: string;
  hint?: string;
  action?: ReactNode;
  figure?: HairlineScene;
}) {
  return (
    <section className="empty">
      <HairlineFigure scene={figure} />
      <div>
        <h2>{title}</h2>
        {hint && <p>{hint}</p>}
        {action}
      </div>
    </section>
  );
}
export function More({ to, children }: { to: string; children: ReactNode }) {
  return (
    <Link className="text-action" to={to}>
      {children}
      <ArrowRight size={16} />
    </Link>
  );
}
export function PosterViewButton() {
  const t = useText();
  const views = useViewPreferences();
  const posters = views?.views.catalogView === "posters";
  const label = t("海报墙", "Poster wall");
  if (!views) return null;
  return (
    <button type="button" className="icon-btn poster-view-button" aria-label={label} title={label}
      aria-pressed={posters} aria-disabled={views.disabled}
      onClick={() => {
        if (!views.disabled) views.choose({ setting: "catalogView", mode: posters ? "standard" : "posters" });
      }}>
      <GalleryHorizontalEnd size={18} aria-hidden />
    </button>
  );
}
export function Grid({
  films,
  initialLimit = 48,
  searchFrom,
}: {
  films: Film[];
  initialLimit?: number;
  searchFrom?: string;
}) {
  const [limit, setLimit] = useTabListLimit(initialLimit),
    visible = Math.max(limit, initialLimit),
    t = useText();
  return (
    <>
      <div className="poster-grid">
        {films.slice(0, visible).map((f) => (
          <Card key={`${f.source}+${f.id}`} film={f} searchFrom={searchFrom} />
        ))}
      </div>
      {films.length > visible && (
        <div className="pagination">
          <Button className="secondary" onPress={() => setLimit(visible + 48)}>
            {t("显示更多", "Show more")} ({Math.min(48, films.length - visible)}
            )
          </Button>
        </div>
      )}
    </>
  );
}
export function Poster({
  film,
  provider,
}: {
  provider?: Catalogue;
  film: Pick<Film, "poster"> & Partial<Pick<Film, "title" | "source" | "poster_source">>;
}) {
  const [failed, setFailed] = useState("");
  const allowed = useEnabledSourceKeys("playback");
  const visible = (!film.source || allowed?.has(film.source)) && (!film.poster_source || allowed?.has(film.poster_source));
  const src = useProviderPoster(visible ? safeMedia(film.poster) : "", provider);
  return (
    <span className="poster">
      {src && failed !== src ? (
        <img
          src={src}
          referrerPolicy="no-referrer"
          onError={() => setFailed(src)}
          loading="lazy"
          decoding="async"
          alt=""
        />
      ) : (
        <span className="poster-placeholder" aria-hidden="true">
          <Clapperboard size={28} strokeWidth={1.4} />
        </span>
      )}
      <span className="poster-play" aria-hidden>
        <Play fill="currentColor" size={20} />
      </span>
    </span>
  );
}
export function Card({
  film,
  searchFrom,
}: {
  film: Film;
  searchFrom?: string;
}) {
  const enabled = usePluginEnabled(`cms:${film.source}`);
  const t = useText();
  if (enabled !== true)
    return <div className="film-card unavailable-film"><Poster film={film} /><strong>{film.title}</strong>
      <small>{enabled === false ? t("片源不可用", "Source unavailable") : film.source_name}</small></div>;
  return (
    <Link
      className="film-card"
      state={searchFrom ? { searchFrom } : undefined}
      to={filmLink(film)}
    >
      <Poster film={film} />
      <FilmCaption film={film} />
    </Link>
  );
}

export function FilmCaption({ film, source = film.source_name }: { film: Film; source?: string }) {
  const release = [film.year === "unknown" ? undefined : film.year, film.remarks || film.type_name]
    .filter(Boolean).join(" · ");
  return (
    <>
      <strong title={film.title}>{film.title}</strong>
      {(release || source) && (
        <small className="film-meta">
          {release && <span className="film-meta-release">{release}</span>}
          {release && source && <span className="film-meta-separator" aria-hidden="true">{" · "}</span>}
          {source && <span className="film-meta-source" title={source}>{source}</span>}
        </small>
      )}
    </>
  );
}
