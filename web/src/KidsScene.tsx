import { SparklesIcon, StarIcon } from "naive-icons";
import { useState } from "react";
import LoadingMascot from "./LoadingMascot";
import { useText } from "./preferences";

export default function KidsScene({ welcome = false, interactive = false }: {
  welcome?: boolean;
  interactive?: boolean;
}) {
  const t = useText();
  const [wave, setWave] = useState(0);
  const greet = () => setWave((value) => value + 1);
  return (
    <div className="kids-scene" aria-hidden={interactive ? undefined : true} data-welcome={welcome || undefined}>
      <SparklesIcon className="kids-scene-sparkle" aria-hidden />
      {interactive ? (
        <button
          type="button"
          className="kids-crab"
          aria-label={t("和小螃蟹打招呼", "Say hello to the little crab")}
          onClick={greet}
          onPointerEnter={(event) => { if (event.pointerType === "mouse") greet(); }}
        >
          <LoadingMascot key={wave} size="scene" greeting={wave ? "wave" : "idle"} />
        </button>
      ) : <img src="/lune.webp" alt="" width="256" height="256" />}
      <StarIcon className="kids-scene-star" aria-hidden />
    </div>
  );
}
