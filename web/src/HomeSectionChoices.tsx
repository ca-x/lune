import { ArrowDown, ArrowUp } from "lucide-react";
import { useText } from "./preferences";

export function HomeSectionChoices<T extends string>({
  items,
  selected,
  label,
  change,
}: {
  items: readonly T[];
  selected: T[];
  label: (id: T) => string;
  change: (sections: T[]) => void;
}) {
  const t = useText();
  const ordered = [
    ...selected,
    ...items.filter((id) => !selected.includes(id)),
  ];
  function move(index: number, offset: number) {
    const next = [...selected];
    [next[index], next[index + offset]] = [next[index + offset], next[index]];
    change(next);
  }
  return (
    <ol>
      {ordered.map((id, index) => {
        const name = label(id);
        const on = index < selected.length;
        return (
          <li key={id}>
            <label>
              <input
                type="checkbox"
                checked={on}
                onChange={() =>
                  change(
                    on
                      ? selected.filter((item) => item !== id)
                      : [...selected, id],
                  )
                }
              />
              <span>{name}</span>
            </label>
            {on && (
              <div className="douban-order">
                <button
                  type="button"
                  className="icon-btn"
                  aria-disabled={index === 0}
                  aria-label={t(`上移${name}`, `Move ${name} up`)}
                  onClick={() => {
                    if (index > 0) move(index, -1);
                  }}
                >
                  <ArrowUp size={16} aria-hidden />
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-disabled={index === selected.length - 1}
                  aria-label={t(`下移${name}`, `Move ${name} down`)}
                  onClick={() => {
                    if (index < selected.length - 1) move(index, 1);
                  }}
                >
                  <ArrowDown size={16} aria-hidden />
                </button>
              </div>
            )}
          </li>
        );
      })}
    </ol>
  );
}
