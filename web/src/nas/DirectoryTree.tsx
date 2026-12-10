import { useState } from "react";
import { useInfiniteQuery } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, Folder, FolderOpen, HardDrive } from "lucide-react";
import { api, query } from "../api";
import { usePlugins } from "../plugins";
import { useText } from "../preferences";
import type { Item, Source } from "./api";

export type FolderLink = Pick<Item, "id" | "name">;

type BranchProps = {
  source: string;
  folder: FolderLink[];
  parent: string;
  ancestors: ReadonlySet<string>;
  navigate: (folder: FolderLink[]) => void;
};

const pageSize = 100;

function Branches({ source, folder, parent, ancestors, navigate }: BranchProps) {
  const t = useText();
  const { user } = usePlugins();
  const folderId = folder.at(-1)?.id;
  const pages = useInfiniteQuery({
    queryKey: ["nas-library", user, "items", "directories", source, folderId],
    queryFn: ({ pageParam, signal }) => api<{ items: FolderLink[]; total: number }>(
      query("/api/nas/items", { source, parent: folderId, folders: "true", limit: pageSize, offset: pageParam }),
      { signal, cache: "no-store" },
    ),
    initialPageParam: 0,
    getNextPageParam: (lastPage, _, offset) => offset + pageSize < lastPage.total ? offset + pageSize : undefined,
    staleTime: 30_000,
    retry: false,
  });
  if (pages.isPending) return <p className="nas-directory-status" role="status">{t("正在加载目录…", "Loading folders…")}</p>;
  if (pages.isError && !pages.isFetchNextPageError) {
    return <button type="button" className="nas-directory-status text-action" onClick={() => void pages.refetch()}>{t("目录加载失败 · 重试", "Could not load folders · Retry")}</button>;
  }
  const children = pages.data?.pages.flatMap((page) => page.items) ?? [];
  if (!children.length) return <p className="nas-directory-status">{t("没有子目录", "No subfolders")}</p>;
  return (
    <ul className="nas-directory-list">
      {children.map((child) => <FolderBranch key={child.id} child={child} source={source} folder={folder} parent={parent} ancestors={ancestors} navigate={navigate} />)}
      {pages.hasNextPage && (
        <li>
          <button type="button" className="nas-directory-status text-action" disabled={pages.isFetchingNextPage} onClick={() => void pages.fetchNextPage()}>
            {pages.isFetchingNextPage ? t("正在加载…", "Loading…") : pages.isFetchNextPageError ? t("重试加载", "Retry loading") : t("加载更多目录", "Load more folders")}
          </button>
        </li>
      )}
    </ul>
  );
}

function FolderBranch({ child, folder, ancestors, navigate, ...props }: BranchProps & { child: FolderLink }) {
  const t = useText();
  const [disclosure, setDisclosure] = useState<{ open: boolean; parent: string }>();
  const current = props.parent === child.id;
  const open = disclosure?.parent === props.parent ? disclosure.open : !!disclosure?.open || ancestors.has(child.id);
  const trail = [...folder, child];
  const Icon = open ? FolderOpen : Folder;
  return (
    <li>
      <div className="nas-directory-row" data-current={current || undefined}>
        <button type="button" className="nas-directory-toggle" aria-expanded={open} aria-label={open ? t(`折叠 ${child.name}`, `Collapse ${child.name}`) : t(`展开 ${child.name}`, `Expand ${child.name}`)} onClick={() => setDisclosure({ open: !open, parent: props.parent })}>
          {open ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />}
        </button>
        <button type="button" className="nas-directory-link" aria-current={current ? "location" : undefined} title={child.name} onClick={() => navigate(trail)}>
          <Icon size={16} aria-hidden /><span dir="auto">{child.name}</span>
        </button>
      </div>
      {open && <Branches {...props} folder={trail} ancestors={ancestors} navigate={navigate} />}
    </li>
  );
}

export default function DirectoryTree({ source, trail, parent, searching, navigate }: {
  source: Source;
  trail: FolderLink[];
  parent: string;
  searching: boolean;
  navigate: (folder: FolderLink[]) => void;
}) {
  const t = useText();
  const [expanded, setExpanded] = useState(false);
  const root = !searching && !parent;
  return (
    <aside className="nas-directory" data-expanded={expanded}>
      <h2>{t("目录", "Folders")}</h2>
      <button className="nas-directory-disclosure" type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        <Folder size={18} aria-hidden /> {t("目录", "Folders")} <ChevronDown size={16} aria-hidden />
      </button>
      <nav className="nas-directory-nav" aria-label={t("存储目录树", "Storage folders")}>
        <div className="nas-directory-row nas-directory-root" data-current={root || undefined}>
          <button type="button" className="nas-directory-link" aria-current={root ? "location" : undefined} onClick={() => navigate([])} title={source.name}>
            <HardDrive size={17} aria-hidden /><span dir="auto">{source.name}</span>
          </button>
        </div>
        <Branches source={source.id} folder={[]} parent={parent} ancestors={new Set(trail.map((item) => item.id))} navigate={navigate} />
      </nav>
    </aside>
  );
}
