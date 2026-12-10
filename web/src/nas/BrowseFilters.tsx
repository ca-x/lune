import { FilterStrip, type FilterOption } from "../collectionFilters";
import { useText } from "../preferences";

const kinds = [
  ["all", "全部", "All"],
  ["movie", "电影", "Movies"],
  ["series", "连续剧", "TV series"],
  ["audio", "音频", "Audio"],
  ["folders", "文件夹", "Folders"],
] as const;
const orders = [
  ["name", "名称", "Name"],
  ["newest", "最近年代", "Newest year"],
  ["largest", "文件大小", "File size"],
] as const;

export type Selection = {
  kind: typeof kinds[number][0];
  sort: typeof orders[number][0];
  decade: string;
};
export const defaultSelection: Selection = { kind: "all", sort: "name", decade: "" };

export function readSelection(params: URLSearchParams): Selection {
  const decade = params.get("decade") ?? "";
  return {
    kind: kinds.find(([id]) => id === params.get("kind"))?.[0] || "all",
    sort: orders.find(([id]) => id === params.get("sort"))?.[0] || "name",
    decade: /^(18|19|20)\d0$/.test(decade) ? decade : "",
  };
}

export function filterParams(selection: Selection) {
  return {
    kind: selection.kind === "all" ? undefined : selection.kind,
    sort: selection.sort === "name" ? undefined : selection.sort,
    decade: selection.decade || undefined,
  };
}

export default function BrowseFilters({ selected, decades, change }: {
  selected: Selection;
  decades: readonly number[];
  change: (selection: Selection) => void;
}) {
  const t = useText();
  const years: FilterOption[] = [["", "全部", "All"]];
  const available = new Set(decades);
  if (selected.decade) available.add(Number(selected.decade));
  for (const year of [...available].sort((a, b) => b - a)) {
    years.push([String(year), `${year}年代`, `${year}s`]);
  }
  return (
    <div className="discovery-media-filters nas-browse-filters">
      <FilterStrip label={t("类型", "Type")} options={kinds} selected={selected.kind} t={t}
        choose={(kind) => change({ ...selected, kind, decade: kind === "audio" ? "" : selected.decade })} />
      {years.length > 1 && (
        <FilterStrip label={t("年代", "Decade")} options={years} selected={selected.decade} t={t}
          choose={(decade) => change({ ...selected, decade })} />
      )}
      <FilterStrip label={t("排序", "Sort")} options={orders} selected={selected.sort} t={t}
        choose={(sort) => change({ ...selected, sort })} />
    </div>
  );
}
