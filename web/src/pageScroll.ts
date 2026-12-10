/** Pointer-driven layouts scroll the workspace. Touch and LazyCat mobile use native page scrolling. */
export function pageScrollViewport() {
  if (!matchMedia("(pointer: fine)").matches || document.documentElement.hasAttribute("data-lazycat-mobile")) return null;
  return document.querySelector<HTMLElement>(".workspace-scroll");
}

export function pageScrollElement() {
  return pageScrollViewport() ?? document.scrollingElement ?? document.documentElement;
}

export function scrollPage(top: number) {
  const target = pageScrollViewport() ?? window;
  target.scrollTo({ top, behavior: "instant" });
}
