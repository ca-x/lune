import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight, Film as FilmIcon, Search, X } from "lucide-react";
import { createPortal } from "react-dom";
import { useLocation, useNavigate } from "react-router-dom";
import { api, filmLink, query, type Film } from "./api";
import { usePlugins } from "./plugins";
import { useText } from "./preferences";
import { ListSkeleton } from "./ListSkeleton";
import "./quick-search.css";

type QuickTitle = Pick<Film, "id" | "title" | "year" | "source" | "source_name">;
const endpoint = "/api/search/quick";

function QuickSearchDialog({ initial, onClose }: { initial: string; onClose: () => void }) {
  const t = useText();
  const navigate = useNavigate();
  const { list, user, checkingCmsAccess } = usePlugins();
  const dialog = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const titleId = useId();
  const inputId = useId();
  const optionsId = useId();
  const [value, setValue] = useState(initial);
  const [composing, setComposing] = useState(false);
  const [debounced, setDebounced] = useState("");
  const [active, setActive] = useState<string>();
  const term = composing ? "" : value.trim();
  const ordinarySources = useMemo(() => new Set(list.data?.plugins.flatMap((plugin) =>
    plugin.enabled && !plugin.adult && plugin.id.startsWith("cms:") ? [plugin.id.slice(4)] : [],
  )), [list.data]);
  const ready = list.isSuccess && !checkingCmsAccess && ordinarySources.size > 0;
  const suggestions = useQuery({
    queryKey: [endpoint, user, term],
    enabled: ready && !!term && term === debounced,
    queryFn: ({ signal }) => api<{ items: QuickTitle[] }>(query(endpoint, { q: term, expectedUser: user }), {
      signal, cache: "no-store",
    }),
    staleTime: 30_000,
    gcTime: 60_000,
    networkMode: "always",
    retry: false,
  });
  const items = ready && term === debounced
    ? suggestions.data?.items.filter((item) => ordinarySources.has(item.source)) ?? []
    : [];
  const selectedIndex = items.findIndex((item) => filmLink(item) === active);
  const activeId = selectedIndex < 0 ? undefined : `${optionsId}-${selectedIndex}`;
  const requesting = !!term && term === debounced && ready && suggestions.isFetching;

  useLayoutEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    input.current?.focus();
    return () => modal.close();
  }, []);
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(term), 240);
    return () => window.clearTimeout(timer);
  }, [term]);
  useEffect(() => {
    if (activeId) document.getElementById(activeId)?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  function open(path: string) {
    dialog.current?.close();
    onClose();
    navigate(path);
  }
  function change(next: string) {
    setValue(next);
    setActive(undefined);
  }
  function keys(event: KeyboardEvent<HTMLInputElement>) {
    if (composing || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) {
      if (event.key === "Enter") event.preventDefault();
      return;
    }
    if (event.key === "Enter" && selectedIndex >= 0) {
      event.preventDefault();
      open(filmLink(items[selectedIndex]));
      return;
    }
    if (!items.length || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const index = selectedIndex < 0
      ? (step === 1 ? 0 : items.length - 1)
      : (selectedIndex + step + items.length) % items.length;
    setActive(filmLink(items[index]));
  }
  const status = items.length
    ? t(`${items.length} 条片名建议`, items.length === 1 ? "1 title suggestion" : `${items.length} title suggestions`)
    : requesting || (!!term && list.isPending)
      ? t("正在查找片名…", "Looking up titles…")
      : term && (list.isError || (term === debounced && suggestions.isError))
        ? t("暂时无法联想片名。", "Title suggestions are unavailable.")
        : term && term === debounced
          ? t("没有匹配的片名。", "No matching titles.")
          : "";

  return createPortal(
    <dialog ref={dialog} className="quick-search-dialog" aria-labelledby={titleId} closedby="any"
      onClose={(event) => { if (!event.currentTarget.open) onClose(); }}
      onCancel={(event) => {
        event.preventDefault();
        if (!composing) onClose();
      }}>
      <header className="quick-search-heading">
        <h2 id={titleId}>{t("快捷搜索", "Quick search")}</h2>
        <button type="button" className="icon-btn" aria-label={t("关闭", "Close")} onClick={onClose}>
          <X size={19} aria-hidden="true" />
        </button>
      </header>
      <form className="quick-search-form" role="search" onSubmit={(event) => {
        event.preventDefault();
        if (!composing) open(query("/search", { q: value.trim() }));
      }}>
        <label className="sr-only" htmlFor={inputId}>{t("搜索片名", "Search titles")}</label>
        <div className="search-box quick-search-field">
          <Search size={19} aria-hidden="true" />
          <input ref={input} id={inputId} name="q" role="combobox" autoComplete="off" autoCapitalize="none"
            enterKeyHint="search" maxLength={150} placeholder={t("片名或拼音首字母", "Title or pinyin initials")}
            aria-autocomplete="list" aria-expanded={items.length > 0} aria-controls={items.length ? optionsId : undefined}
            aria-activedescendant={activeId}
            value={value} onChange={(event) => change(event.currentTarget.value)} onKeyDown={keys}
            onCompositionStart={() => setComposing(true)} onCompositionEnd={() => setComposing(false)} />
          {value && <button type="button" className="icon-btn" aria-label={t("清空搜索", "Clear search")} onClick={() => {
            change("");
            input.current?.focus();
          }}><X size={16} aria-hidden="true" /></button>}
        </div>
        <div className="quick-search-actions">
          <span>{t("联想近期更新的片名", "Suggestions from recent additions")}</span>
          <button type="submit" className="text-action">
            {t("完整搜索", "Full search")} <ArrowRight size={16} aria-hidden="true" />
          </button>
        </div>
        <p role="status" className={items.length || !status ? "sr-only" : "quick-search-status"}>{status}</p>
        {!items.length && requesting && <ListSkeleton count={3} label={null} />}
        {!!items.length && <ul id={optionsId} className="quick-search-options" role="listbox" aria-label={t("片名建议", "Title suggestions")}>
          {items.map((item, index) => {
            const path = filmLink(item);
            return (
              <li id={`${optionsId}-${index}`} key={path} role="option" aria-selected={index === selectedIndex}
                onMouseDown={(event) => event.preventDefault()} onClick={() => open(path)}>
                <FilmIcon size={20} aria-hidden="true" />
                <span className="quick-search-match">
                  <strong>{item.title}</strong>
                  <small>{[item.year, item.source_name].filter(Boolean).join(" · ")}</small>
                </span>
                <ArrowRight size={16} aria-hidden="true" />
              </li>
            );
          })}
        </ul>}
      </form>
    </dialog>,
    document.body,
  );
}

export function QuickSearch() {
  const t = useText();
  const { pathname, search } = useLocation();
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const label = t("快捷搜索", "Quick search");
  const title = `${label} (Ctrl/⌘+K)`;
  useEffect(() => {
    function shortcut(event: globalThis.KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.repeat ||
          event.isComposing || event.defaultPrevented || event.key.toLowerCase() !== "k" ||
          document.querySelector("dialog[open]")) return;
      event.preventDefault();
      event.stopPropagation();
      if (document.activeElement === document.body) button.current?.focus();
      setOpen(true);
    }
    window.addEventListener("keydown", shortcut, true);
    return () => window.removeEventListener("keydown", shortcut, true);
  }, []);
  return (
    <>
      <button ref={button} type="button" className="icon-btn" aria-label={label} title={title}
        aria-haspopup="dialog" aria-expanded={open} aria-keyshortcuts="Control+K Meta+K"
        onClick={(event) => { event.currentTarget.focus(); setOpen(true); }}>
        <Search size={20} aria-hidden="true" />
      </button>
      {open && <QuickSearchDialog initial={pathname === "/search" ? new URLSearchParams(search).get("q") || "" : ""}
        onClose={() => setOpen(false)} />}
    </>
  );
}
