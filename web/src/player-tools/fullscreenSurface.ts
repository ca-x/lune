export function isPlayerFullscreen(player: HTMLElement) {
  return player.closest("[data-web-fullscreen]") !== null ||
    player.ownerDocument.fullscreenElement?.contains(player) === true;
}

export function observePlayerFullscreen(player: HTMLElement, change: (active: boolean) => void) {
  const doc = player.ownerDocument;
  const stage = player.closest(".cinema-stage");
  let previous: boolean | undefined;
  function update() {
    const active = isPlayerFullscreen(player);
    if (active === previous) return;
    previous = active;
    change(active);
  }
  const observer = new MutationObserver(update);
  if (stage) observer.observe(stage, { attributes: true, attributeFilter: ["data-web-fullscreen"] });
  doc.addEventListener("fullscreenchange", update);
  update();
  return () => {
    observer.disconnect();
    doc.removeEventListener("fullscreenchange", update);
  };
}
