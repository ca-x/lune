import { useState, type ReactNode, type ComponentProps } from "react";
import { Link } from "react-router-dom";
import { Button as AriaButton, Input } from "react-aria-components";
import {
  ArrowRight,
  Clapperboard,
  CircleAlert,
  LoaderCircle,
  Play,
} from "lucide-react";
import { filmLink, safeMedia, type Film } from "./api";
import { useLang, useText } from "./preferences";
import { localizedSiteName, retranslateKnownMessage } from "./messages";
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
export function Waiting({ children }: { children?: ReactNode }) {
  const t = useText();
  return (
    <div className="notice waiting" role="status">
      <LoaderCircle size={18} />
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
}: {
  title: string;
  hint?: string;
  action?: ReactNode;
}) {
  return (
    <section className="empty">
      <span className="empty-mark">
        <Clapperboard size={28} strokeWidth={1.5} />
      </span>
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
export function Grid({
  films,
  initialLimit = 48,
  searchFrom,
}: {
  films: Film[];
  initialLimit?: number;
  searchFrom?: string;
}) {
  const [limit, setLimit] = useState(initialLimit),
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
}: {
  film: Pick<Film, "poster"> & { title?: string };
}) {
  const [failed, setFailed] = useState("");
  const src = safeMedia(film.poster);
  return (
    <span className="poster">
      {src && failed !== src ? (
        <img
          src={src}
          onError={() => setFailed(src)}
          loading="lazy"
          decoding="async"
          alt=""
        />
      ) : (
        <span className="poster-monogram" aria-hidden>
          {Array.from(film.title || "")[0] || <Clapperboard size={28} />}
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
  return (
    <Link
      className="film-card"
      state={searchFrom ? { searchFrom } : undefined}
      to={filmLink(film)}
    >
      <Poster film={film} />
      <strong>{film.title}</strong>
      <small>
        {[
          film.year === "unknown" ? undefined : film.year,
          film.remarks || film.type_name,
          film.source_name,
        ]
          .filter(Boolean)
          .join(" · ")}
      </small>
    </Link>
  );
}
