import { Avatar, Button, Card, Skeleton } from "animal-island-ui";
import { AlertCircleIcon, MoonStarIcon } from "naive-icons";
import { localizedSiteName } from "./messages";
import { useLang, useText } from "./preferences";

export function KidsBrand({ name }: { name?: string }) {
  const lang = useLang();
  return <span className="brand">
    <Avatar size={40} src="/lune.webp" alt="" icon={<MoonStarIcon size={26} />} aria-hidden />
    <span>{localizedSiteName(name, lang)}</span>
  </span>;
}

const titleWidths = [70, 85, 62, 78, 58, 82, 67];

export function KidsGridSkeleton({ label }: { label?: string }) {
  const t = useText();
  return <>
    <span className="sr-only" role="status">{label ?? t("正在加载…", "Loading…")}</span>
    <ul className="kids-poster-grid kids-skeleton-grid" aria-hidden="true">
      {titleWidths.map((width) => <li key={width}>
        <Card className="kids-film-card">
          <div className="kids-poster">
            <Skeleton className="kids-skeleton-shape" variant="rect" heightValue="100%" active={false} />
          </div>
          <div className="kids-film-title">
            <Skeleton className="kids-skeleton-shape" variant="text" width={`${width}%`} active={false} />
          </div>
        </Card>
      </li>)}
    </ul>
  </>;
}

export function KidsFeedback({ children, retry, id, role = "alert" }: {
  children: string;
  retry?: () => void;
  id?: string;
  role?: "alert" | "status";
}) {
  const t = useText();
  return <Card className="kids-feedback" type="dashed" role={role} id={id}>
    <AlertCircleIcon size={24} aria-hidden />
    <span>{children}</span>
    {retry && <Button size="large" onClick={retry}>{t("重试", "Retry")}</Button>}
  </Card>;
}
