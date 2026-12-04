import { query } from './api';

export type Option = readonly [string, string, string];

const movieCharts: Option[] = [
  ['全部', '全部', 'All'],
  ['热门', '热门电影', 'Popular films'],
  ['最新', '最新电影', 'Latest films'],
  ['豆瓣高分', '豆瓣高分', 'Highly rated'],
  ['冷门佳片', '冷门佳片', 'Hidden gems'],
];
const tvCharts: Option[] = [
  ['全部', '全部', 'All'],
  ['最近热门', '最近热门', 'Recently popular'],
];
export const seriesTypes: Option[] = [
  ['series', '剧集', 'TV series'],
  ['animation', '动漫', 'Animation'],
  ['variety', '综艺', 'Variety shows'],
];
export const documentaryType = ['documentary', '纪录片', 'Documentaries'] as const;
export type DoubanChannel = 'movie' | 'tv' | typeof documentaryType[0];
const movieRegions: Option[] = [
  ['全部', '全部', 'All'],
  ['华语', '华语', 'Chinese-language'],
  ['欧美', '欧美', 'Western'],
  ['韩国', '韩国', 'South Korean'],
  ['日本', '日本', 'Japanese'],
];
const tvRegions: Option[] = [
  ['tv', '全部', 'All'],
  ['tv_domestic', '国产', 'Chinese'],
  ['tv_american', '欧美', 'Western'],
  ['tv_japanese', '日本', 'Japanese'],
  ['tv_korean', '韩国', 'South Korean'],
];
const showRegions: Option[] = [
  ['show', '全部', 'All'],
  ['show_domestic', '国内', 'Chinese'],
  ['show_foreign', '国外', 'International'],
];
const limitedRegions: Record<string, Option[]> = {
  animation: [['tv_animation', '全部', 'All']],
  documentary: [['tv_documentary', '全部', 'All']],
};

export function doubanRegions(kind: string, group: string) {
  if (kind === 'movie') return movieRegions;
  if (group === 'variety') return showRegions;
  return limitedRegions[group] ?? tvRegions;
}

export function doubanCharts(kind: string, group: string, mode: string) {
  if (mode === 'list') return movieCharts.slice(1);
  if (kind === 'movie') return movieCharts;
  return limitedRegions[group] ? tvCharts.slice(1) : tvCharts;
}

type DoubanFilters = { kind: string; group: string; mode: string; tag: string; category: string };
function selection(options: Option[], value: string | null, fallback: string) {
  return options.some(([id]) => id === value) && value !== null ? value : fallback;
}

export function doubanFilters(params: URLSearchParams, defaultChannel: DoubanChannel = 'movie'): DoubanFilters {
  const requestedKind = params.get('kind');
  const kind = (requestedKind ?? (defaultChannel === 'movie' ? 'movie' : 'tv')) === 'tv' ? 'tv' : 'movie';
  const requestedGroup = params.get('genre') ?? (requestedKind === null && defaultChannel === 'documentary' ? 'documentary' : null);
  const group = kind === 'tv' ? requestedGroup === 'documentary' ? 'documentary' : selection(seriesTypes, requestedGroup, 'series') : 'series';
  const mode = group !== 'documentary' && params.get('view') === 'tags' ? 'list' : 'categories';
  const regions = doubanRegions(kind, group);
  const tag = selection(doubanCharts(kind, group, mode), params.get('chart'), kind === 'movie' || mode === 'list' ? '热门' : '最近热门');
  return { kind, group, mode, tag, category: selection(regions, params.get('region'), regions[0][0]) };
}

export function doubanFilterPath(f: DoubanFilters) {
  return query('/discover', {
    provider: 'douban', kind: f.kind, genre: f.kind === 'tv' && f.group !== 'series' ? f.group : undefined,
    view: f.mode === 'list' ? 'tags' : undefined, chart: f.tag,
    region: f.mode === 'categories' && f.category !== doubanRegions(f.kind, f.group)[0][0] ? f.category : undefined,
  });
}

const recommendRegions: Record<string, string> = {
  tv_domestic: '中国大陆', tv_american: '欧美', tv_japanese: '日本', tv_korean: '韩国',
  show_domestic: '华语', show_foreign: '国外',
};

export function doubanListingPath(f: DoubanFilters, page?: string) {
  if (f.mode === 'list') return query('/api/douban', { type: f.kind, tag: f.tag, page });
  if (f.tag === '全部') {
    const selected = doubanRegions(f.kind, f.group)[0][0] !== f.category;
    return query('/api/douban/recommends', {
      kind: f.kind,
      format: f.kind === 'tv' ? f.group === 'variety' ? '综艺' : '电视剧' : undefined,
      region: selected ? recommendRegions[f.category] ?? f.category : undefined,
      page,
    });
  }
  return query('/api/douban/categories', {
    kind: f.kind, category: f.kind === 'movie' ? f.tag : f.group === 'variety' ? 'show' : 'tv',
    type: f.category, page,
  });
}
