import { useEffect, useRef, useState } from "react";

export function useShelfScroll(itemCount: number) {
  const rail = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  useEffect(() => {
    const el = rail.current;
    if (!el) return;
    const measure = () => {
      const left = el.scrollLeft > 2;
      const right = el.scrollWidth - el.clientWidth - el.scrollLeft > 2;
      setEdges((old) => old.left === left && old.right === right ? old : { left, right });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    measure();
    el.addEventListener("scroll", measure, { passive: true });
    return () => {
      observer.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, [itemCount]);
  const move = (direction: number) => {
    const el = rail.current;
    const first = el?.firstElementChild;
    const second = first?.nextElementSibling;
    if (!el || !first || !second) return;
    const stride = second.getBoundingClientRect().left - first.getBoundingClientRect().left;
    if (stride <= 0) return;
    const step = Math.max(1, Math.floor(el.clientWidth / stride));
    const current = Math.round(el.scrollLeft / stride);
    el.scrollTo({
      left: (current + direction * step) * stride,
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
    });
  };
  return { rail, edges, move };
}
