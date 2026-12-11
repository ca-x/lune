import { lazy, Suspense } from "react";
import "./hairline-figure.css";

export type HairlineScene =
  | "access" | "cloud" | "devices" | "discovery" | "downloads" | "favorites" | "filter"
  | "history" | "library" | "live" | "lookup" | "no-results" | "playback"
  | "plugins" | "rooms" | "sources" | "storage";

const Drawing = lazy(() => import("@lucasmarkes/hairline/react").then(({
  Basket, Cabinet, Dish, Drawer, Hub, Loupe, Padlock, Patch, Phone, Plug, Query,
  Relay, Sieve, Slow, Stack, Terrain, Turntable,
}) => {
  const figures = {
    access: Padlock,
    cloud: Hub,
    devices: Phone,
    discovery: Terrain,
    downloads: Slow,
    favorites: Basket,
    filter: Sieve,
    history: Stack,
    library: Cabinet,
    live: Dish,
    lookup: Loupe,
    "no-results": Query,
    playback: Turntable,
    plugins: Plug,
    rooms: Relay,
    sources: Patch,
    storage: Drawer,
  } satisfies Record<HairlineScene, typeof Stack>;
  return { default: ({ scene }: { scene: HairlineScene }) => {
    const Figure = figures[scene];
    return <Figure intensity={0.48} />;
  } };
}));

export default function HairlineFigure({ scene }: { scene: HairlineScene }) {
  return (
    <div className="hairline-figure" data-hairline-scene={scene} aria-hidden="true">
      <Suspense fallback={null}><Drawing scene={scene} /></Suspense>
    </div>
  );
}
