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
  ['top250', 'Top 250', 'Top 250'],
];
const tvCharts: Option[] = [
  ['全部', '全部', 'All'],
  ['最近热门', '最近热门', 'Recently popular'],
  ['最新', '最新', 'Latest'],
  ['豆瓣高分', '豆瓣高分', 'Highly rated'],
];
const movieTagRegions: Option[] = [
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
export const doubanYears: Option[] = [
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
const movieTagGenres: Option[] = [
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
  ['歌舞', '歌舞', 'Musical'],
  ['武侠', '武侠', 'Wuxia'],
  ['灾难', '灾难', 'Disaster'],
  ['西部', '西部', 'Western'],
  ['短片', '短片', 'Short films'],
];
const seriesGenres: Option[] = [
  ...movieTagGenres.filter(([key]) => !['动画', '纪录片', '西部', '短片'].includes(key)),
  ['剧情', '剧情', 'Drama'],
  ['古装', '古装', 'Costume drama'],
  ['家庭', '家庭', 'Family'],
];
const varietyGenres: Option[] = [
  ['全部', '全部', 'All'],
  ['真人秀', '真人秀', 'Reality TV'],
  ['脱口秀', '脱口秀', 'Talk shows'],
  ['音乐', '音乐', 'Music'],
  ['歌舞', '歌舞', 'Musical'],
];
export const seriesTypes: Option[] = [
  ['series', '剧集', 'TV series'],
  ['animation', '动漫', 'Animation'],
  ['variety', '综艺', 'Variety shows'],
];
export const documentaryType = ['documentary', '纪录片', 'Documentaries'] as const;
export type DoubanChannel = 'movie' | 'tv' | typeof documentaryType[0];
const hiddenGemRegions = movieTagRegions.filter(([key]) => ['全部', '华语', '欧美', '韩国', '日本'].includes(key));
const tvTagRegions: Option[] = [...movieTagRegions, ['国外', '国外', 'International']];
const regionAliases: Record<string, string> = {
  tv_domestic: '华语', tv_american: '欧美', tv_japanese: '日本', tv_korean: '韩国',
  show_domestic: '华语', show_foreign: '国外',
};

export function doubanFilterOptions(kind: string, group: string, mode: string, chart: string) {
  const charts = kind === 'movie' ? movieCharts : tvCharts;
  if (kind === 'movie' && mode === 'categories' && chart === 'top250')
    return { regions: [], genres: [], years: [], charts };
  const hiddenGems = kind === 'movie' && mode === 'categories' && chart === '冷门佳片';
  const regions = hiddenGems ? hiddenGemRegions : kind === 'movie' ? movieTagRegions : tvTagRegions;
  const genres = hiddenGems || group === 'documentary' || group === 'animation' ? []
    : kind === 'movie' ? movieTagGenres : group === 'variety' ? varietyGenres : seriesGenres;
  return { regions, genres, years: hiddenGems ? [] : doubanYears, charts };
}

type DoubanFilters = { kind: string; group: string; mode: string; tag: string; filter: DoubanTagFilters };
export type DoubanTagFilters = { region?: string; year?: string; genre?: string };

function selection(options: Option[], value: string | null) {
  return value && value !== '全部' && options.some(([id]) => id === value) ? value : undefined;
}

export function doubanFilters(params: URLSearchParams, defaultChannel: DoubanChannel = 'movie'): DoubanFilters {
  const requestedKind = params.get('kind');
  const kind = (requestedKind ?? (defaultChannel === 'movie' ? 'movie' : 'tv')) === 'tv' ? 'tv' : 'movie';
  const legacyFormat = params.get('format');
  const defaultGroup = requestedKind === null && defaultChannel === 'documentary' || legacyFormat === '纪录片' ? 'documentary'
    : legacyFormat === '动漫' ? 'animation' : legacyFormat === '综艺' ? 'variety' : 'series';
  const requestedGroup = params.get('genre') ?? defaultGroup;
  const group = kind === 'movie' ? 'series' : requestedGroup === 'documentary' ? 'documentary'
    : selection(seriesTypes, requestedGroup) ?? 'series';
  const mode = group !== 'documentary' && params.get('view') === 'tags' ? 'list' : 'categories';
  const charts = kind === 'movie' ? movieCharts : tvCharts;
  const requestedChart = params.get('chart');
  const defaultChart = mode === 'list' ? '全部' : kind === 'movie' ? '热门' : '最近热门';
  const tag = requestedChart === '全部' ? '全部'
    : mode === 'categories' ? selection(charts, requestedChart) ?? defaultChart : defaultChart;
  const options = doubanFilterOptions(kind, group, mode, tag);
  const region = params.get('region');
  return {
    kind, group, mode, tag,
    filter: {
      region: selection(options.regions, region && (regionAliases[region] ?? region)),
      year: selection(options.years, params.get('year')),
      genre: selection(options.genres, params.get('tagGenre') ?? (mode === 'list' ? requestedChart : null)),
    },
  };
}

export function doubanFilterPath(f: DoubanFilters) {
  return query('/discover', {
    provider: 'douban', kind: f.kind, genre: f.kind === 'tv' && f.group !== 'series' ? f.group : undefined,
    view: f.mode === 'list' ? 'tags' : undefined,
    chart: f.mode === 'list' ? undefined : f.tag,
    region: f.filter.region,
    year: f.filter.year,
    tagGenre: f.filter.genre,
  });
}

export function doubanListingPath(f: DoubanFilters, page?: string) {
  if (f.kind === 'movie' && f.mode === 'categories' && f.tag === 'top250') {
    return query('/api/douban/top250', { page });
  }
  if (f.kind === 'movie' && f.mode === 'categories' && f.tag === '冷门佳片') {
    return query('/api/douban/categories', { kind: 'movie', label: f.tag, region: f.filter.region, page });
  }
  const { region, year, genre } = f.filter;
  // The home shelves use the same unfiltered listings and query cache.
  if (f.mode === 'categories' && f.group !== 'documentary' && !region && !year && !genre
      && f.tag === (f.kind === 'movie' ? '热门' : '最近热门')) {
    const format = f.kind !== 'tv' ? undefined
      : f.group === 'animation' ? '动漫' : f.group === 'variety' ? '综艺' : '电视剧';
    return query('/api/douban/categories', { kind: f.kind, label: f.tag, format, page });
  }
  const sort = f.tag === '最新' ? 'R' : f.tag === '豆瓣高分' ? 'S'
    : f.tag === '热门' || f.tag === '最近热门' ? 'U' : 'T';
  const category = f.group === 'documentary' ? '纪录片' : f.group === 'animation' ? '动画' : genre;
  const format = f.kind !== 'tv' || f.group === 'documentary' ? undefined
    : f.group === 'variety' ? '综艺' : '电视剧';
  return query('/api/douban/recommends', {
    kind: f.kind, category, format, region, year, sort, page,
  });
}
