import { query } from "../api";
import type { Item } from "./api";

export function nasPlaybackHref(
  item: Pick<Item, "id" | "sourceId" | "kind"> & { series?: { id: string } | null },
) {
  return query("/nas/play", {
    source: item.sourceId,
    id: item.series?.id ?? item.id,
    ep: item.series && item.kind === "video" ? item.id : undefined,
  });
}

export function nasPlaybackState(location: { search: string }) {
  return { nasFrom: `/nas${location.search}` };
}
