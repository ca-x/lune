import { ChevronLeft, ChevronRight } from "lucide-react";
import { useText } from "./preferences";
import "./media-steps.css";

type Props = {
  controls?: string;
  label?: string;
  labels?: readonly [string, string];
  previous: boolean;
  next: boolean;
  move: (direction: -1 | 1) => void;
  onImage?: boolean;
};

export default function MediaSteps({ controls, label, labels, previous, next, move, onImage }: Props) {
  const t = useText();
  const names = labels ?? [t("向前浏览", "Scroll back"), t("向后浏览", "Scroll forward")];
  return (
    <div className="media-steps" data-on-image={onImage || undefined}
      role={label ? "group" : undefined} aria-label={label}>
      <button type="button" aria-label={names[0]} aria-controls={controls}
        aria-disabled={!previous} onClick={() => previous && move(-1)}>
        <ChevronLeft size={20} aria-hidden="true" />
      </button>
      <button type="button" aria-label={names[1]} aria-controls={controls}
        aria-disabled={!next} onClick={() => next && move(1)}>
        <ChevronRight size={20} aria-hidden="true" />
      </button>
    </div>
  );
}
