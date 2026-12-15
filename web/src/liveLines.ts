type Line = { name: string; group: string; tvgId: string; favoriteKey: string };

export function channelLines<T extends Line>(rows: T[], current: T | undefined) {
  const groups = new Map<string, T[]>();
  let lines: T[] = [];
  for (const row of rows) {
    const key = JSON.stringify([row.group, row.name, row.tvgId]);
    const group = groups.get(key) ?? [];
    group.push(row);
    groups.set(key, group);
    if (row === current) lines = group;
  }
  const channels = Array.from(groups.values(), (group) =>
    group === lines && current ? current : group[0],
  );
  return { channels, lines };
}
