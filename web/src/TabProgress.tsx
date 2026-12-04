import { createContext, useContext, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type SetStateAction } from "react";
import { useLocation, useNavigationType } from "react-router-dom";

const tabPaths = ["/", "/nas", "/discover", "/live", "/favorites", "/history"] as const;
type Tab = (typeof tabPaths)[number];

type Visit = {
  entry: string;
  href: string;
  state?: Record<string, unknown>;
  top: number;
  limit?: number;
};

export const TabProgressContext = createContext<Visit | undefined>(undefined);

export function useTabProgress() {
  const location = useLocation();
  const navigation = useNavigationType();
  const visits = useRef(new Map<Tab, Visit>());
  const main = useRef<HTMLElement>(null);
  const previousPath = useRef(location.pathname);
  const restoring = useRef(false);
  const tab = tabPaths.find((path) => path === location.pathname);

  const { visit, returnTo } = useMemo(() => {
    const { key, pathname, search, state } = location;
    if (!tab || (tab === "/live" && new URLSearchParams(search).has("channel")) ||
        (tab === "/discover" && (state?.discovery?.detail || state?.discovery?.playerFrom))) return {};

    const href = pathname + search;
    const previous = visits.current.get(tab);
    const returnTo = previous && previous.href === href && (
      state?.resumeTabFrom === previous.entry || (navigation === "POP" && key === previous.entry)
    ) ? previous : undefined;
    let listState;
    if (tab === "/discover" && state?.discovery) {
      const { provider, filters, pages } = state.discovery;
      listState = { discovery: { provider, filters, pages } };
    } else if (tab === "/nas" && state?.nasSource) {
      listState = { nasSource: state.nasSource, nasTrail: state.nasTrail };
    }
    const visit: Visit = { entry: key, href, state: listState, top: returnTo?.top ?? 0, limit: returnTo?.limit };
    return { visit, returnTo };
  }, [location, navigation, tab]);

  useLayoutEffect(() => {
    const changedPage = previousPath.current !== location.pathname;
    previousPath.current = location.pathname;
    if (tab && visit) visits.current.set(tab, visit);

    function record() {
      if (visit && !restoring.current) visit.top = window.scrollY;
    }
    const target = returnTo?.top;
    if (target === undefined && changedPage && navigation !== "POP")
      window.scrollTo({ top: 0, behavior: "instant" });

    let observer: ResizeObserver | undefined;
    let timer: number | undefined;
    function stop() {
      observer?.disconnect();
      window.clearTimeout(timer);
      restoring.current = false;
    }
    function settle(clamp: boolean) {
      if (!restoring.current || target === undefined) return;
      const scroll = document.scrollingElement ?? document.documentElement;
      const end = Math.max(0, scroll.scrollHeight - scroll.clientHeight);
      if (target > end + 1 && !clamp) return;
      stop();
      window.scrollTo({ top: Math.min(target, end), behavior: "instant" });
      record();
    }
    function takeOver() {
      if (!restoring.current) return;
      stop();
      record();
    }
    function scrollWithKeyboard(event: KeyboardEvent) {
      if (["ArrowDown", "ArrowUp", "PageDown", "PageUp", "Home", "End", " "].includes(event.key)) takeOver();
    }

    if (target !== undefined) {
      restoring.current = true;
      settle(false);
      if (restoring.current) {
        if (changedPage && navigation !== "POP") window.scrollTo({ top: 0, behavior: "instant" });
        if (main.current && typeof ResizeObserver !== "undefined") {
          observer = new ResizeObserver(() => settle(false));
          observer.observe(main.current);
        }
        timer = window.setTimeout(() => settle(true), 10_000);
      }
    }
    record();
    if (!visit) return;
    window.addEventListener("scroll", record, { passive: true });
    window.addEventListener("wheel", takeOver, { passive: true });
    window.addEventListener("touchmove", takeOver, { passive: true });
    window.addEventListener("keydown", scrollWithKeyboard);
    return () => {
      stop();
      window.removeEventListener("scroll", record);
      window.removeEventListener("wheel", takeOver);
      window.removeEventListener("touchmove", takeOver);
      window.removeEventListener("keydown", scrollWithKeyboard);
    };
  }, [location.pathname, navigation, returnTo, tab, visit]);

  function destination(path: Tab) {
    const saved = path === tab && visit ? visit : visits.current.get(path);
    return {
      to: saved?.href ?? path,
      state: saved && { ...saved.state, resumeTabFrom: saved.entry },
      onClick: (event: MouseEvent<HTMLAnchorElement>) => {
        if (visit && !restoring.current && !event.defaultPrevented && event.button === 0 &&
            !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) visit.top = window.scrollY;
      },
    };
  }

  return { main, visit, destination };
}

export function useTabListLimit(initial: number) {
  const visit = useContext(TabProgressContext);
  const [local, setLocal] = useState(initial);
  const limit = visit?.limit ?? local;
  useLayoutEffect(() => {
    if (visit) visit.limit = limit;
  }, [visit, limit]);
  function setLimit(next: SetStateAction<number>) {
    const value = typeof next === "function" ? next(limit) : next;
    if (visit) visit.limit = value;
    setLocal(value);
  }
  return [limit, setLimit] as const;
}
