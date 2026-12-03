import { useText } from "./preferences";
import "./list-skeleton.css";

type Variant = "rows" | "posters" | "wide" | "cards";

const itemCounts: Record<Variant, number> = { rows: 5, posters: 8, wide: 4, cards: 3 };

export function ListSkeleton({
  variant = "rows",
  className,
  count = itemCounts[variant],
  label,
}: {
  variant?: Variant;
  className?: string;
  count?: number;
  label?: string | null;
}) {
  const t = useText();
  const illustrated = variant === "posters" || variant === "wide";
  const layout = className ?? (illustrated ? "poster-grid" : "list-skeleton-stack");
  return (
    <div className="list-skeleton">
      {label !== null && (
        <span className="sr-only" role="status">{label ?? t("正在加载…", "Loading…")}</span>
      )}
      <div className={`list-skeleton-items list-skeleton-${variant} ${layout}`} aria-hidden="true" inert>
        {Array.from({ length: count }, (_, i) => illustrated ? (
          <div className="film-card" key={i}>
            <span className="poster list-skeleton-block" />
            <span className="list-skeleton-block list-skeleton-title" />
            <span className="list-skeleton-block list-skeleton-detail" />
          </div>
        ) : (
          <div className="list-skeleton-entry" key={i}>
            {variant === "rows" && <span className="list-skeleton-mark list-skeleton-block" />}
            <span className="list-skeleton-copy">
              <span className="list-skeleton-block list-skeleton-title" />
              <span className="list-skeleton-block list-skeleton-detail" />
            </span>
            <span className="list-skeleton-action list-skeleton-block" />
          </div>
        ))}
      </div>
    </div>
  );
}
