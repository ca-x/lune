import "./collection-filters.css";

export type FilterOption<T extends string = string> = readonly [value: T, zh: string, en: string];

export function FilterStrip<T extends string>({ label, selected, options, choose, t }: {
  label: string;
  selected: T;
  options: readonly FilterOption<T>[];
  choose: (id: T) => void;
  t: (zh: string, en: string) => string;
}) {
  return (
    <div className="discovery-filter-row" role="group" aria-label={label}>
      <span aria-hidden="true">{label}</span>
      <div>
        {options.map(([id, zh, en]) => (
          <button key={id} type="button" aria-pressed={id === selected} onClick={() => choose(id)}>
            {t(zh, en)}
          </button>
        ))}
      </div>
    </div>
  );
}
