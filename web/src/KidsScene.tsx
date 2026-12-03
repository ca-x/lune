import { SparklesIcon, StarIcon } from "naive-icons";

export default function KidsScene({ welcome = false }: { welcome?: boolean }) {
  return (
    <div className="kids-scene" aria-hidden="true" data-welcome={welcome || undefined}>
      <SparklesIcon className="kids-scene-sparkle" />
      <img src="/lune.webp" alt="" width="256" height="256" />
      <StarIcon className="kids-scene-star" />
    </div>
  );
}
