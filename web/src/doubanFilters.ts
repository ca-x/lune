function query(path: string, params: Record<string, string | number | undefined>) {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== "") search.set(key, String(value));
  }
  const text = search.toString();
  return text ? `${path}?${text}` : path;
}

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
export const movieTagRegions: Option[] = [
  ['全部', '全部', 'All'],
  ['华语', '华语', 'Chinese'],
  ['欧美', '欧美', 'Western'],
  ['中国大陆', '中国大陆', 'Mainland China'],
  ['中国香港', '中国香港', 'Hong Kong'],
  ['中国台湾', '中国台湾', 'Taiwan'],
  ['美国', '美国', 'United States'],
  ['韩国', '韩国', 'South Korea'],
  ['日本', '日本', 'Japan'],
  ['英国', '英国', 'United Kingdom'],
  ['法国', '法国', 'France'],
  ['德国', '德国', 'Germany'],
  ['印度', '印度', 'India'],
  ['泰国', '泰国', 'Thailand'],
  ['俄罗斯', '俄罗斯', 'Russia'],
  ['加拿大', '加拿大', 'Canada'],
  ['澳大利亚', '澳大利亚', 'Australia'],
];
export const movieTagYears: Option[] = [
  ['全部', '全部', 'All'],
  ['2026', '2026', '2026'],
  ['2025', '2025', '2025'],
  ['2024', '2024', '2024'],
  ['2023', '2023', '2023'],
  ['2022', '2022', '2022'],
  ['2021', '2021', '2021'],
  ['2020', '2020', '2020'],
  ['2019', '2019', '2019'],
  ['2010年代', '2010 年代', '2010s'],
  ['2000年代', '2000 年代', '2000s'],
  ['90年代', '90 年代', '1990s'],
  ['80年代', '80 年代', '1980s'],
];
export const movieTagGenres: Option[] = [
  ['全部', '全部', 'All'],
  ['喜剧', '喜剧', 'Comedy'],
  ['爱情', '爱情', 'Romance'],
  ['动作', '动作', 'Action'],
  ['科幻', '科幻', 'Sci-fi'],
  ['悬疑', '悬疑', 'Mystery'],
  ['犯罪', '犯罪', 'Crime'],
  ['惊悚', '惊悚', 'Thriller'],
  ['冒险', '冒险', 'Adventure'],
  ['动画', '动画', 'Animation'],
  ['奇幻', '奇幻', 'Fantasy'],
  ['恐怖', '恐怖', 'Horror'],
  ['战争', '战争', 'War'],
  ['传记', '传记', 'Biography'],
  ['纪录片', '纪录片', 'Documentary'],
  ['历史', '历史', 'History'],
  ['音乐', '音乐', 'Music'],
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

/// Chart lists become one tag inside the same combined filter request.
export function chartLabels(chart: string) {
  const labels: Record<string, string> = {
    '热门': '热门',
    '最新': '最新',
    '豆瓣高分': '豆瓣高分',
    '冷门佳片': '冷门佳片',
    '最近热门': '最近热门',
  };
  return chart === '全部' ? [] : [labels[chart] ?? chart];
}

/// Region names differ between chart categories and the tag endpoint.
export function filterRegion(value: string) {
  if (!value || value === '全部' || value === 'tv') return undefined;
  const mapped: Record<string, string> = {
    tv_domestic: '华语',
    tv_american: '欧美',
    tv_japanese: '日本',
    tv_korean: '韩国',
    show_domestic: '华语',
    show_foreign: '国外',
  };
  return mapped[value] ?? value;
}

type DoubanFilters = { kind: string; group: string; mode: string; tag: string; tagKind: string; category: string; filter: DoubanTagFilters };
export type DoubanTagFilters = { region?: string; year?: string; genre?: string; format?: string };
function selection(options: Option[], value: string | null, fallback: string) {
  return options.some(([id]) => id === value) && value !== null ? value : fallback;
}

export function doubanFilters(params: URLSearchParams, defaultChannel: DoubanChannel = 'movie'): DoubanFilters {
  const requestedKind = params.get('kind');
  const kind = (requestedKind ?? (defaultChannel === 'movie' ? 'movie' : 'tv')) === 'tv' ? 'tv' : 'movie';
  const requestedGroup = params.get('view') === 'tags' ? null : params.get('genre') ?? (requestedKind === null && defaultChannel === 'documentary' ? 'documentary' : null);
  const group = kind === 'tv' ? requestedGroup === 'documentary' ? 'documentary' : selection(seriesTypes, requestedGroup, 'series') : 'series';
  const mode = group !== 'documentary' && params.get('view') === 'tags' ? 'list' : 'categories';
  const regions = doubanRegions(kind, group);
  const tag = mode === 'list'
    ? params.get('chart') || '热门'
    : selection(doubanCharts(kind, group, mode), params.get('chart'), kind === 'movie' ? '热门' : '最近热门');
  const tagKind = params.get('tagKind') || (mode === 'list' ? 'chart' : 'chart');
  const filter: DoubanTagFilters = {
    region: params.get('region') || undefined,
    year: params.get('year') || undefined,
    genre: params.get('tagGenre') || undefined,
    format: params.get('format') || undefined,
  };
  return { kind, group, mode, tag, tagKind, category: selection(regions, params.get('region'), regions[0][0]), filter };
}

export function doubanFilterPath(f: DoubanFilters) {
  return query('/discover', {
    provider: 'douban', kind: f.kind, genre: f.kind === 'tv' && f.group !== 'series' ? f.group : undefined,
    view: f.mode === 'list' ? 'tags' : undefined,
    chart: f.mode === 'list' ? f.tag === '热门' ? undefined : f.tag : f.tag,
    tagKind: undefined,
    region: f.mode === 'list' ? f.filter.region : f.mode === 'categories' && f.category !== doubanRegions(f.kind, f.group)[0][0] ? f.category : undefined,
    year: f.mode === 'list' ? f.filter.year : undefined,
    tagGenre: f.mode === 'list' ? f.filter.genre : undefined,
    format: f.mode === 'list' ? f.filter.format : undefined,
  });
}

const recommendRegions: Record<string, string> = {
  tv_domestic: '中国大陆', tv_american: '欧美', tv_japanese: '日本', tv_korean: '韩国',
  show_domestic: '华语', show_foreign: '国外',
};

export function doubanListingPath(f: DoubanFilters, page?: string) {
  if (f.mode === 'list') {
    const tag = f.tag === '热门' ? undefined : f.tag;
    return query('/api/douban/recommends', {
      kind: f.kind, region: f.filter.region, year: f.filter.year,
      category: f.filter.genre ?? tag, format: f.filter.format, page,
    });
  }
  const labels = chartLabels(f.tag);
  const filtered =
    f.filter.year !== undefined ||
    f.filter.genre !== undefined ||
    f.filter.format !== undefined ||
    filterRegion(f.category) !== undefined;
  if (!filtered) {
    return query('/api/douban/categories', {
      kind: f.kind,
      category: f.kind === 'movie' ? f.tag : f.group === 'variety' ? 'show' : 'tv',
      type: f.category,
      page,
    });
  }
  return query('/api/douban/recommends', {
    kind: f.kind,
    format: f.kind === 'tv' ? (f.group === 'variety' ? '综艺' : '电视剧') : undefined,
    region: filterRegion(f.category),
    year: f.filter.year,
    category: f.filter.genre,
    label: labels.length ? labels.join(' ') : undefined,
    page,
  });
}
