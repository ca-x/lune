import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { ApiError } from "./api";
import IdentityDialog from "./IdentityDialog";
import { ListSkeleton } from "./ListSkeleton";
import { providerDetail, type Subject } from "./providerData";
import { type Catalogue, useProviderRoutes, dataRoute } from "./providerRoutes";
import { useProviderPoster } from "./useProviderPoster";
import { useText } from "./preferences";
import { Problem } from "./ui";
import "./local-routes.css";

export function RouteSettingsLink() {
  const t = useText();
  return (
    <Link to="/play-stats?section=settings" className="text-action">
      {t("本地线路设置", "Local route settings")}
    </Link>
  );
}
export default function ProviderDetail({
  provider,
  item,
  kind,
  close,
}: {
  provider: Catalogue;
  item: Subject;
  kind: string;
  close: () => void;
}) {
  const t = useText(),
    routes = useProviderRoutes();
  const { choice, key } = dataRoute(routes, provider);
  const data = useQuery({
    queryKey: [...key, "detail", item.id, kind],
    queryFn: ({ signal }) =>
      providerDetail(provider, item.id, kind, choice, signal),
    retry: false,
  });
  const detail = data.error instanceof ApiError && data.error.status < 500 ? undefined : data.data;
  const image = useProviderPoster(detail?.image || "", provider);
  return (
    <IdentityDialog
      title={
        detail?.title ||
        (routes.acceleration[`${provider}Data`] === true
          ? item.title
          : t("条目详情", "Title details"))
      }
      onDismiss={close}
    >
      <div className="provider-detail-content">
        {data.isPending ? (
          <ListSkeleton variant="cards" count={1} label={t("正在加载条目详情…", "Loading title details…")} />
        ) : (
          <>
            {detail && (
              <>
                {image && <img src={image} alt="" referrerPolicy="no-referrer" />}
                <small>
                  {[
                    detail.subtitle,
                    detail.date,
                    detail.rating && `${t("评分", "Rating")} ${detail.rating}`,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </small>
                <p dir="auto">
                  {detail.summary || t("暂无简介。", "No synopsis available.")}
                </p>
                <Link className="text-action" to={`/search?q=${encodeURIComponent(detail.title)}`}>
                  {t("搜索片库", "Search library")}
                </Link>
              </>
            )}
            {data.isError && (
              <>
                <Problem retry={data.refetch}>
                  {t("当前线路无法加载详情。", "This route could not load the details.")}
                </Problem>
                <RouteSettingsLink />
              </>
            )}
          </>
        )}
      </div>
    </IdentityDialog>
  );
}
