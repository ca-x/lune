import { useEffect, useRef, useState } from "react";
import { acquireLazyCatFullscreen } from "../lazycatMobile";

export function useWebFullscreen() {
  const stage = useRef<HTMLDivElement>(null);
  const webToggle = useRef<HTMLButtonElement>(null);
  const [webFullscreen, setWebFullscreen] = useState(false);

  useEffect(() => {
    const player = stage.current;
    if (!webFullscreen || !player) return;
    const releaseHostFullscreen = acquireLazyCatFullscreen();
    const siblings: HTMLElement[] = [];
    // Keep the underlying page outside the tab order while the player fills the viewport.
    for (let node: HTMLElement | null = player; node?.parentElement; node = node.parentElement) {
      for (const sibling of node.parentElement.children) {
        if (sibling !== node && sibling instanceof HTMLElement && !sibling.inert) {
          sibling.inert = true;
          siblings.push(sibling);
        }
      }
      if (node.parentElement === document.body) break;
    }
    function escape(event: KeyboardEvent) {
      if (event.key === "Escape" && !document.fullscreenElement && !event.defaultPrevented) {
        event.preventDefault();
        setWebFullscreen(false);
        webToggle.current?.focus({ preventScroll: true });
      }
    }
    player.addEventListener("keydown", escape);
    return () => {
      releaseHostFullscreen?.();
      player.removeEventListener("keydown", escape);
      siblings.forEach((sibling) => { sibling.inert = false; });
    };
  }, [webFullscreen]);

  function toggleWebFullscreen() {
    setWebFullscreen((active) => !active);
    webToggle.current?.focus({ preventScroll: true });
  }

  return { stage, webToggle, webFullscreen, toggleWebFullscreen };
}
