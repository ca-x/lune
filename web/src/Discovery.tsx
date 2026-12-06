import { lazy, Suspense, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent, type ReactNode } from 'react';
import { Button as SelectButton, Label, ListBox, ListBoxItem, Popover, Select as AriaSelect, SelectValue } from 'react-aria-components';
import { Link, useLocation, useNavigate, useSearchParams } from 'react-router-dom';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowLeft,
  ArrowRight,
  CalendarDays,
  Check,
  ChevronDown,
  Clapperboard,
  Compass,
  ExternalLink,
  Play,
  Search as SearchIcon,
  Settings2,
  Star,
  X,
} from 'lucide-react';
import './Discovery.css';
import { providerListing, type Subjects } from './providerData';
import { dataRoute, isCatalogue, useProviderRoutes } from './providerRoutes';
import { useProviderPoster } from './useProviderPoster';
import { usePlugins } from './plugins';
import ProviderDetail, { RouteSettingsLink } from './ProviderDetail';
import { api, ApiError, query, useApi, type Site } from './api';
import { useLang, type Lang } from './preferences';
import { TrackRelease } from './Tracking';
import IdentityDialog from './IdentityDialog';
import { ListSkeleton } from './ListSkeleton';
import { Button, Empty, Problem, Waiting } from './ui';
import { documentaryType, doubanCharts, doubanFilterPath, doubanFilters, doubanListingPath, doubanRegions, movieTagGenres, movieTagRegions, movieTagYears, seriesTypes, type DoubanChannel, type Option } from './doubanFilters';
import { cloudDriveDestination, cloudDriveNames, useCloudDriveChannels } from './cloudDriveChannels';

const CloudLibrary = lazy(() => import('./CloudLibrary'));

const names = {
  bangumi: ['Bangumi', 'Bangumi'],
  douban: ['豆瓣', 'Douban'],
  bilibili: ['哔哩哔哩', 'Bilibili'],
  youtube: ['YouTube', 'YouTube'],
  tmdb: ['TMDB', 'TMDB'],
  shortdrama: ['短剧', 'Short dramas'],
  acg: ['动漫订阅', 'Anime feeds'],
  netdisk: ['网盘搜索', 'Cloud search'],
  ai: ['观影推荐', 'AI picks'],
} as const;
type Provider = keyof typeof names;
type Reason = 'disabled' | 'unconfigured' | 'demo';
type ProviderInfo = { id: Provider; available: boolean; reason: Reason | null };
type Status = {
  providers: ProviderInfo[];
  tmdbActor: boolean;
  tmdbReleases: boolean;
  youtubeRegions: string[];
};
type Item = {
  id: string;
  title: string;
  url?: string;
  image?: string;
  subtitle?: string;
  date?: string;
  weekday?: number;
  rating?: string;
  accessCode?: string;
  enclosure?: string;
};
type Listing = { items: Item[]; next?: string };
type Text = (zh: string, en: string) => string;
const providerIds = Object.keys(names) as Provider[];
const weekdays = [
  ['周一', 'Monday'],
  ['周二', 'Tuesday'],
  ['周三', 'Wednesday'],
  ['周四', 'Thursday'],
  ['周五', 'Friday'],
  ['周六', 'Saturday'],
  ['周日', 'Sunday'],
] as const;
const media: Option[] = [
  ['movie', '电影', 'Films'],
  ['tv', '剧集', 'TV shows'],
];
const doubanViews: Option[] = [
  ['charts', '分类榜单', 'Category charts'],
  ['tags', '标签片单', 'Tagged lists'],
];
const discoverTypes = [
  { id: 'movie', provider: 'douban', zh: '电影', en: 'Films' },
  { id: 'tv', provider: 'douban', zh: '剧集', en: 'Series' },
  { id: documentaryType[0], provider: 'douban', zh: documentaryType[1], en: documentaryType[2] },
  { id: 'shortdrama', provider: 'shortdrama', zh: '短剧', en: 'Short dramas' },
] as const;
const allTypes = discoverTypes.map(({ id }) => id);
type DiscoverType = (typeof allTypes)[number];
function readDiscoverTypes(key: string): DiscoverType[] {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? 'null') as { visible?: unknown } | unknown[] | null;
    if (Array.isArray(saved)) return allTypes.filter((id) => id === 'documentary' || saved.includes(id));
    const visible = saved?.visible;
    if (Array.isArray(visible)) return allTypes.filter((id) => visible.includes(id));
  } catch {
    // The page still works with the default categories when storage is unavailable.
  }
  return allTypes;
}
const feeds: Option[] = [
  ['mikan', '蜜柑计划', 'Mikan'],
  ['dmhy', '动漫花园', 'DMHY'],
  ['acgrip', 'ACG.RIP', 'ACG.RIP'],
];

function localizedError(error: unknown, t: Text) {
  if (error instanceof ApiError) {
    if (error.message === `Provider returned HTTP ${error.status}`) return t('数据服务未能处理请求，请重试或切换线路。', 'The provider could not complete this request. Retry or choose another route.');
    if (error.status === 401) return t('请登录后再试。', 'Sign in to continue.');
    if (error.status === 403)
      return t(
        '此服务当前不可用，请检查站点配置。',
        'This service is unavailable. Check the site configuration.',
      );
    if (error.status === 400 || error.status === 422)
      return t('请检查查询条件后再试。', 'Check your search options and try again.');
    if (error.status === 502)
      return t('上游服务暂时无法提供结果。', 'The provider could not return results.');
  }
  return t('请求失败，请重试。', 'The request failed. Please try again.');
}
function Select({
  name,
  label,
  value,
  onChange,
  options,
  t,
}: {
  name: string;
  label: string;
  value: string;
  onChange: (s: string) => void;
  options: readonly Option[];
  t: Text;
}) {
  const selected = options.find(([key]) => key === value);
  return (
    <AriaSelect className="discovery-select" name={name} value={selected ? `option:${value}` : null}
      onChange={(key) => { if (key !== null) onChange(String(key).slice('option:'.length)); }}>
      <Label>{label}</Label>
      <SelectButton className="discovery-select-button">
        <SelectValue /><ChevronDown size={16} aria-hidden />
      </SelectButton>
      <Popover className="discovery-select-popup" placement="bottom end" offset={4}>
        <ListBox className="discovery-select-list">
          {options.map(([key, zh, en]) => (
            <ListBoxItem key={key} id={`option:${key}`} textValue={t(zh, en)}>
              {({ isSelected }) => <>{t(zh, en)}{isSelected && <Check size={16} aria-hidden />}</>}
            </ListBoxItem>
          ))}
        </ListBox>
      </Popover>
    </AriaSelect>
  );
}
function FilterStrip({ label, selected, options, choose, t }: {
  label: string;
  selected: string;
  options: readonly Option[];
  choose: (id: string) => void;
  t: Text;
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
function dayString(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
}
function defaults(provider: Provider, status: Status) {
  const now = new Date();
  const end = new Date(now.getFullYear(), now.getMonth() + 1, 0);
  return {
    q: '',
    kind: 'movie',
    group: 'series',
    tag: '热门',
    tagKind: 'chart',
    category: '全部',
    feed: 'mikan',
    weekday: String(now.getDay() || 7),
    region: status.youtubeRegions[0] || 'US',
    mode:
      provider === 'tmdb'
        ? status.tmdbReleases
          ? 'releases'
          : 'actor'
        : provider === 'douban'
          ? 'categories'
          : 'list',
    from: dayString(now),
    to: dayString(end),
  };
}
type Filters = ReturnType<typeof defaults>;
type VideoProvider = 'youtube' | 'bilibili';
function isVideo(id: Provider): id is VideoProvider {
  return id === 'youtube' || id === 'bilibili';
}
type ArtworkLayout = 'compact' | 'landscape' | 'portrait';
function artworkLayout(provider: Provider, items?: Item[]): ArtworkLayout {
  if (provider === 'douban') return 'portrait';
  if (items && !items.some((item) => item.image && /^https?:\/\//i.test(item.image))) return 'compact';
  if (isVideo(provider)) return 'landscape';
  return ['bangumi', 'tmdb', 'shortdrama'].includes(provider) ? 'portrait' : 'compact';
}
function DiscoveryListSkeleton({ provider, t }: { provider: Provider; t: Text }) {
  const layout = artworkLayout(provider);
  return (
    <ListSkeleton
      variant={layout === 'portrait' ? 'posters' : layout === 'landscape' ? 'wide' : 'rows'}
      className={`discovery-grid discovery-grid-${layout}`}
      label={t('正在加载发现结果…', 'Loading discovery results…')}
    />
  );
}
const videoIds = { youtube: /^[A-Za-z0-9_-]{11}$/, bilibili: /^BV1[A-Za-z0-9]{9}$/ };
function directVideoId(provider: VideoProvider, value: string) {
  if (provider === 'bilibili' && videoIds.bilibili.test(value)) return value;
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return undefined;
  }
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.port) return;
  const host = url.hostname;
  const path = url.pathname;
  let id: string | undefined | null;
  if (provider === 'bilibili') {
    if (['bilibili.com', 'www.bilibili.com', 'm.bilibili.com'].includes(host))
      id = path.match(/^\/video\/([^/]+)\/?$/)?.[1];
  } else if (host === 'youtu.be') id = path.match(/^\/([^/]+)\/?$/)?.[1];
  else if (['youtube.com', 'www.youtube.com', 'm.youtube.com'].includes(host)) {
    id =
      path === '/watch'
        ? url.searchParams.get('v')
        : path.match(/^\/(?:embed|shorts|live|v)\/([^/]+)\/?$/)?.[1];
  } else if (host === 'www.youtube-nocookie.com') id = path.match(/^\/embed\/([^/]+)\/?$/)?.[1];
  return id && videoIds[provider].test(id) ? id : undefined;
}
function videoLinks(provider: VideoProvider, id: string) {
  if (!videoIds[provider].test(id)) return;
  return provider === 'youtube'
    ? {
        watch: `https://www.youtube.com/watch?v=${id}`,
        embed: `https://www.youtube-nocookie.com/embed/${id}?autoplay=1&playsinline=1&rel=0`,
      }
    : {
        watch: `https://www.bilibili.com/video/${id}/`,
        embed: `https://player.bilibili.com/player.html?bvid=${id}&autoplay=1`,
      };
}
function enclosureHref(value?: string) {
  if (!value) return;
  try {
    const url = new URL(value);
    if (['https:', 'http:'].includes(url.protocol) && !url.username && !url.password) return url.href;
    if (
      url.protocol === 'magnet:' &&
      !url.host &&
      !url.pathname &&
      url.searchParams.getAll('xt').some((xt) => /^urn:btih:(?:[\da-f]{40}|[a-z2-7]{32})$/i.test(xt))
    )
      return url.href;
  } catch {
    /* Invalid upstream enclosure. */
  }
}
function listingPath(id: Provider, f: Filters, cursor: string | undefined) {
  const q = f.q.trim();
  if (isVideo(id)) {
    const video = directVideoId(id, q);
    if (video) return query(`/api/${id}/video`, { id: video });
  }
  switch (id) {
    case 'youtube':
      return query(`/api/youtube/${q ? 'search' : 'popular'}`, {
        q,
        regionCode: f.region,
        pageToken: cursor,
      });
    case 'bilibili':
      return query(`/api/bilibili/${q ? 'search' : 'popular'}`, { q, page: cursor });
    case 'bangumi':
      return query('/api/bangumi/calendar', { weekday: f.weekday });
    case 'douban':
      return doubanListingPath(f, cursor);
    case 'tmdb':
      if (f.mode === 'actor')
        return q ? query('/api/tmdb/actor', { type: f.kind, actor: q, page: cursor }) : '';
      if (f.mode === 'calendar')
        return query('/api/release-calendar', { type: f.kind, dateFrom: f.from, dateTo: f.to, page: cursor });
      return query('/api/tmdb/releases', { type: f.kind, page: cursor });
    case 'netdisk':
      return q ? query('/api/netdisk/search', { q }) : '';
    case 'acg':
      return q ? query(`/api/acg/${f.feed}`, { q, page: cursor }) : '';
    case 'shortdrama':
      return query(`/api/shortdrama/${q ? 'search' : 'list'}`, { q, page: cursor });
    case 'ai':
      return '';
  }
}
function ExternalVideo({ provider, href, t }: { provider: VideoProvider; href: string; t: Text }) {
  const name = t(names[provider][0], names[provider][1]);
  return (
    <a className="discovery-action" href={href} target="_blank" rel="noopener noreferrer">
      <ExternalLink size={15} aria-hidden="true" />
      {t(`在${name}观看`, `Watch on ${name}`)}
    </a>
  );
}
function VideoPlayer({
  item,
  provider,
  close,
  t,
}: {
  item: Item;
  provider: VideoProvider;
  close: () => void;
  t: Text;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const name = t(names[provider][0], names[provider][1]);
  const links = videoLinks(provider, item.id);
  useEffect(() => {
    const node = dialog.current;
    node?.showModal();
    return () => node?.close();
  }, []);
  if (!links) return null;
  return (
    <dialog
      className="discovery-player"
      ref={dialog}
      aria-labelledby={titleId}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <header>
        <h2 id={titleId} dir="auto">
          {item.title}
        </h2>
        <button
          className="icon-btn"
          type="button"
          aria-label={t('返回结果', 'Back to results')}
          onClick={close}
          autoFocus
        >
          <X size={20} />
        </button>
      </header>
      <iframe
        src={links.embed}
        title={t(`${name}播放器 · ${item.title}`, `${name} player · ${item.title}`)}
        loading="lazy"
        allow="autoplay; encrypted-media; fullscreen; picture-in-picture"
        allowFullScreen
        referrerPolicy="strict-origin-when-cross-origin"
      />
      <footer>
        <ExternalVideo provider={provider} href={links.watch} t={t} />
      </footer>
    </dialog>
  );
}
function ResultCard({
  item,
  provider,
  play,
  details,
  t,
  lang,
  layout,
  first,
  directSearch,
}: {
  item: Item;
  provider: Provider;
  play: (item: Item, trigger: HTMLButtonElement) => void;
  details: (item: Item) => void;
  t: Text;
  lang: Lang;
  layout: ArtworkLayout;
  first: boolean;
  directSearch: boolean;
}) {
  const [failed, setFailed] = useState('');
  const links = isVideo(provider) ? videoLinks(provider, item.id) : undefined;
  const poster = useProviderPoster(item.image && /^https?:\/\//i.test(item.image) ? item.image : '', isCatalogue(provider) ? provider : undefined);
  const image = poster && poster !== failed ? poster : undefined;
  const posterRating = provider === 'douban' && item.rating && Number(item.rating) > 0;
  const day = item.weekday ? weekdays[item.weekday - 1] : undefined;
  let date = item.date;
  if (date && /^\d{4}-\d{2}-\d{2}(?:T|$)/.test(date)) {
    const stamp = new Date(date.slice(0, 10) + 'T12:00:00');
    if (!Number.isNaN(stamp.valueOf()))
      date = stamp.toLocaleDateString(lang === 'en' ? 'en' : 'zh-CN', {
        year: 'numeric',
        month: 'short',
        day: 'numeric',
      });
  }
  const content = (
    <>
      {(layout !== 'compact' || image || links) && (
        <span className="discovery-art" aria-hidden="true">
          {image ? (
            <img
              src={image}
              width={layout === 'landscape' ? 480 : 240}
              height={layout === 'landscape' ? 270 : 360}
              alt=""
              loading={first ? 'eager' : 'lazy'}
              decoding="async"
              referrerPolicy="no-referrer"
              onError={() => setFailed(image)}
            />
          ) : (
            !links && <Clapperboard size={25} strokeWidth={1.4} />
          )}
          {links && (
            <span className="discovery-play">
              <Play size={16} fill="currentColor" />
            </span>
          )}
          {posterRating && <span className="discovery-poster-rating"><Star size={12} fill="currentColor" />{item.rating}</span>}
        </span>
      )}
      <span className="discovery-caption">
        <strong dir="auto">{item.title}</strong>
        {item.subtitle && <small className="discovery-subtitle" dir="auto">{item.subtitle}</small>}
        {(day || date || item.rating) && (
          <small>
            {(day || date) && <span>{[day && t(day[0], day[1]), date].filter(Boolean).join(' · ')}</span>}
            {item.rating && (
              <span className={posterRating ? 'sr-only' : 'discovery-rating'}>
                {posterRating ? `${t('豆瓣评分', 'Douban rating')} ` : <Star size={13} role="img" aria-label={t('评分', 'Rating')} />}
                {item.rating}
              </span>
            )}
          </small>
        )}
        {item.accessCode && (
          <small>
            {t('提取码', 'Access code')} <code>{item.accessCode}</code>
          </small>
        )}
      </span>
    </>
  );
  if (isVideo(provider)) {
    return (
      <>
        {links ? (
          <>
            <button
              type="button"
              className="discovery-card"
              aria-label={t(`播放 ${item.title}`, `Play ${item.title}`)}
              onClick={(e) => play(item, e.currentTarget)}
            >
              {content}
            </button>
            <ExternalVideo provider={provider} href={links.watch} t={t} />
          </>
        ) : (
          <div className="discovery-card">{content}</div>
        )}
      </>
    );
  }
  const enclosure = provider === 'acg' && enclosureHref(item.enclosure);
  const library = ['bangumi', 'douban', 'tmdb'].includes(provider);
  return (
    <>
      {provider === 'shortdrama' && item.url?.startsWith('/play?') ? (
        <Link to={item.url} className="discovery-card">
          {content}
        </Link>
      ) : directSearch && library && item.title ? (
        <Link className="discovery-card" to={query('/search', { q: item.title })}>
          {content}
        </Link>
      ) : item.url && /^https?:\/\//i.test(item.url) ? (
        <a href={item.url} className="discovery-card" target="_blank" rel="noopener noreferrer">
          {content}
        </a>
      ) : (
        <div className="discovery-card">{content}</div>
      )}
      {(isCatalogue(provider) || library || enclosure) && (
        <div className="discovery-card-actions">
          {isCatalogue(provider) && /^\d+$/.test(item.id) && (
            <button type="button" className="discovery-action" onClick={() => details(item)}>{t('查看详情', 'View details')}</button>
          )}
          {library && (
            <Link className="discovery-action" to={query('/search', { q: item.title })}>
              <SearchIcon size={15} aria-hidden="true" />
              {t('搜索片库', 'Search library')}
            </Link>
          )}
          {enclosure && (
            <a className="discovery-action" href={enclosure} target="_blank" rel="noopener noreferrer">
              <ExternalLink size={15} aria-hidden="true" />
              {enclosure.startsWith('magnet:')
                ? t('打开磁力链接', 'Open magnet link')
                : t('打开种子', 'Open torrent')}
            </a>
          )}
        </div>
      )}
    </>
  );
}
type DiscoveryHistory = {
  provider: Provider;
  filters?: Filters;
  pages?: string[];
  playerFrom?: string;
  detail?: { id: string; title: string; from: string };
};
function Browser({
  id,
  status,
  t,
  lang,
  entry,
  defaultChannel,
}: {
  id: Provider;
  status: Status;
  t: Text;
  lang: Lang;
  entry?: DiscoveryHistory;
  defaultChannel: DoubanChannel;
}) {
  const location = useLocation();
  const [params] = useSearchParams();
  const site = useApi<Site>('/api/server-config');
  const directSearch = site.data?.DiscoveryDirectSearch === true;
  const navigate = useNavigate();
  const [initial] = useState(() => ({ ...defaults(id, status), ...entry?.filters }));
  const applied = id === 'douban' ? { ...initial, ...doubanFilters(params, defaultChannel) } : initial;
  const [draft, setDraft] = useState(applied);
  const pages = entry?.pages ?? [];
  const [player, setPlayer] = useState<Item>();
  const playButton = useRef<HTMLButtonElement | null>(null);
  const mediaHeading = useRef<HTMLHeadingElement>(null);
  const listUrl = location.pathname + location.search;
  function openList(filters: Filters, pages: string[]) {
    void navigate(id === 'douban' ? doubanFilterPath(filters) : listUrl, {
      replace: id === 'douban' || location.state?.fromHomeShelf === true,
      state: { ...location.state, discovery: { provider: id, filters, pages } },
    });
  }
  function changePage(pages: string[]) {
    openList(applied, pages);
    if (id === 'douban') mediaHeading.current?.focus();
  }
  function selectDouban(key: 'view' | 'genre' | 'chart' | 'region' | 'year' | 'tagGenre', value: string) {
    const next = new URLSearchParams(params);
    if (applied.mode === 'list' && key !== 'view') {
      // A tag list accepts one tag at a time. Reuse `chart` as the tag key so
      // the URL stays compatible with the existing filter parser.
      next.delete('region');
      next.delete('year');
      next.delete('tagGenre');
      next.set('chart', value);
      next.set('tagKind', key === 'tagGenre' ? 'genre' : key);
    } else {
      next.set(key === 'tagGenre' ? 'genre' : key, value);
    }
    if (key === 'genre' || key === 'view') {
      next.delete('region');
      next.delete('chart');
    }
    openList({ ...applied, ...doubanFilters(next, defaultChannel) }, []);
  }
  function openDetail({ id: subjectId, title }: Item) {
    void navigate(listUrl, {
      state: { ...location.state, discovery: { provider: id, filters: applied, pages, detail: { id: subjectId, title, from: location.key } } },
      preventScrollReset: true,
    });
  }
  function play(item: Item, trigger: HTMLButtonElement) {
    playButton.current = trigger;
    setPlayer(item);
    void navigate(listUrl, {
      replace: Boolean(entry?.playerFrom),
      state: {
        discovery: {
          provider: id,
          filters: applied,
          pages,
          playerFrom: entry?.playerFrom ?? location.key,
        },
      },
    });
  }
  useEffect(() => {
    if (!entry?.playerFrom) {
      setPlayer(undefined);
      playButton.current?.focus({ preventScroll: true });
      playButton.current = null;
    }
  }, [entry?.playerFrom]);
  const [answer, setAnswer] = useState<{ text: string; lang: Lang }>();
  const [aiError, setAiError] = useState<unknown>();
  const [asking, setAsking] = useState(false);
  const active = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      active.current?.abort();
    },
    [],
  );
  const change = (key: keyof Filters, value: string) =>
    setDraft((prev) => ({
      ...prev,
      [key]: value,
      ...(key === 'kind' ? { category: value === 'tv' ? 'tv' : '全部' } : {}),
    }));
  const path = listingPath(id, applied, pages.at(-1));
  const info = status.providers.find((p) => p.id === id);
  const { user, permissions, list: plugins } = usePlugins();
  const cms = permissions?.playback.keys;
  const douban = permissions?.enabled.has('douban-catalog');
  const routes = useProviderRoutes();
  const group = isCatalogue(id) ? `${id}Data` as const : undefined;
  const catalogueRoute = isCatalogue(id) ? dataRoute(routes, id) : undefined;
  const siteMode = group ? routes.site[group] : '';
  const data = useQuery<Listing & Pick<Subjects, 'fallback'>>({
    queryKey: catalogueRoute ? [...catalogueRoute.key, path]
      : id === 'shortdrama' ? ['discovery', path, user, cms && [...cms].sort()] : ['discovery', path],
    queryFn: ({ signal }) => isCatalogue(id) && catalogueRoute ? providerListing(id, path, catalogueRoute.choice, siteMode, signal) : api<Listing>(path, { signal }),
    enabled: Boolean(path) && info?.available === true && (id !== 'shortdrama' || !!cms?.size) && (id !== 'douban' || douban === true),
    staleTime: id === 'douban' ? 120_000 : undefined,
    refetchOnWindowFocus: id === 'douban',
    retry: false,
  });
  const actor = id === 'tmdb' && draft.mode === 'actor';
  const required = actor || id === 'acg' || id === 'netdisk';
  const showSearch = required || ['youtube', 'bilibili', 'shortdrama'].includes(id);
  const regionOptions = useMemo((): Option[] => {
    if (id !== 'youtube' || !status.youtubeRegions.length) return [];
    const labels = new Intl.DisplayNames([lang === 'zh' ? 'zh-CN' : 'en'], { type: 'region' });
    return status.youtubeRegions.map((code) => {
      const label = labels.of(code) || code;
      return [code, label, label];
    });
  }, [id, lang, status.youtubeRegions]);
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const field = e.currentTarget.elements.namedItem('q') as HTMLInputElement | HTMLTextAreaElement | null;
    if (field?.required && !field.value.trim()) {
      field.setCustomValidity(t('请输入内容。', 'Enter a search term.'));
      field.reportValidity();
      return;
    }
    if (id === 'ai') {
      if (asking) return;
      const controller = new AbortController();
      active.current = controller;
      setAsking(true);
      setAiError(undefined);
      setAnswer(undefined);
      try {
        const reply = await api<{ text: string }>(query('/api/ai-recommend', { expectedUser: user }), {
          method: 'POST',
          body: JSON.stringify({ prompt: draft.q.trim(), lang }),
          signal: controller.signal,
        });
        if (!controller.signal.aborted) setAnswer({ text: reply.text, lang });
      } catch (err) {
        if (!controller.signal.aborted) setAiError(err);
      } finally {
        if (!controller.signal.aborted) setAsking(false);
      }
      return;
    }
    if (
      isVideo(id) &&
      /^(?:[a-z][a-z\d+.-]*:\/\/|\/\/)/i.test(draft.q.trim()) &&
      !directVideoId(id, draft.q.trim())
    ) {
      field?.setCustomValidity(
        t('请粘贴此平台的有效视频链接。', 'Paste a valid video link from this provider.'),
      );
      field?.reportValidity();
      return;
    }
    if (path && path === listingPath(id, draft, undefined) && !pages.length) void data.refetch();
    else openList(draft, []);
  };
  const select = (key: keyof Filters, label: string, options: readonly Option[]) => (
    <Select
      name={key}
      label={label}
      value={draft[key]}
      onChange={(v) => change(key, v)}
      options={options}
      t={t}
    />
  );
  const views: Option[] = [];
  if (status.tmdbReleases)
    views.push(['releases', '近期发行', 'Upcoming & on air'], ['calendar', '发行日历', 'Release calendar']);
  if (status.tmdbActor) views.push(['actor', '演员作品', 'Actor credits']);
  if ((id === 'shortdrama' || id === 'douban') && !permissions) {
    return plugins.isError ? <Problem retry={() => void plugins.refetch()}>{localizedError(plugins.error, t)}</Problem> : <DiscoveryListSkeleton provider={id} t={t} />;
  }
  if (id === 'douban' && !douban) return <Empty title={t('豆瓣片单未启用', 'Douban catalog is off')} action={<Link className="text-action" to="/plugins">{t('打开插件页', 'Open plugins')}</Link>}/>;
  if (id === 'shortdrama' && !cms?.size) {
    return <Empty title={t('服务未启用', 'Provider unavailable')} hint={t('当前账号没有已启用的影视源。', 'This account has no enabled video sources.')} />;
  }
  if (!info?.available) {
    const hint =
      info?.reason === 'demo'
        ? t(
            '在管理设置中关闭演示模式并配置 API 密钥。',
            'Turn off demo mode and configure an API key in administration.',
          )
        : info?.reason === 'unconfigured'
          ? t('管理员完成服务配置后即可使用。', 'This provider needs to be configured by the administrator.')
          : t('管理员已关闭此服务。', 'The administrator has turned this provider off.');
    return <Empty title={t('服务未启用', 'Provider unavailable')} hint={hint} />;
  }
  const name = t(names[id][0], names[id][1]);
  const listing = data.error instanceof ApiError && data.error.status < 500 ? undefined : data.data;
  const listProblem = data.isError && (
    <Problem retry={() => void data.refetch()}>{localizedError(data.error, t)}</Problem>
  );
  let results: ReactNode;
  if (id === 'ai')
    results = asking ? (
      <Waiting>{t('正在生成推荐…', 'Preparing your recommendations…')}</Waiting>
    ) : aiError ? (
      <Problem>{localizedError(aiError, t)}</Problem>
    ) : answer ? (
      <article className="discovery-answer" lang={answer.lang} dir="auto" aria-live="polite">
        {answer.text}
      </article>
    ) : null;
  else if (!path) results = null;
  else if (data.isPending) results = <DiscoveryListSkeleton provider={id} t={t} />;
  else if (!listing) results = listProblem;
  else {
    const items = id === 'shortdrama' ? listing.items.filter(item => {
      if (!item.url?.startsWith('/play?')) return false;
      const source = new URLSearchParams(item.url.slice('/play?'.length)).get('source');
      return source !== null && cms?.has(source);
    }) : listing.items;
    const layout = artworkLayout(id, items);
    const occurrences = new Map<string, number>();
    results = (
      <>
        {items.length === 0 ? (
          <Empty
            title={t('没有找到结果', 'No results found')}
            hint={t('试试其他条件或关键词。', 'Try a different filter or search term.')}
          />
        ) : (
          <ul
            className={`discovery-results discovery-grid discovery-grid-${layout}`}
            data-layout={layout}
            data-catalogue={id === 'douban' || undefined}
            role="list"
            aria-label={t('发现结果', 'Discovery results')}
          >
            {items.map((item, i) => {
              const occurrence = occurrences.get(item.id) ?? 0;
              occurrences.set(item.id, occurrence + 1);
              return (
                <li key={`${item.id}:${occurrence}`}>
                  <ResultCard
                    item={item}
                    provider={id}
                    play={play}
                    details={openDetail}
                    t={t}
                    lang={lang}
                    layout={layout}
                    first={i === 0}
                    directSearch={directSearch}
                  />
                  {id === 'tmdb' && (applied.mode === 'releases' || applied.mode === 'calendar') && (
                    <TrackRelease kind={applied.kind} item={item} />
                  )}
                </li>
              );
            })}
          </ul>
        )}
        {listProblem}
      </>
    );
  }
  const next =
    listing?.next && !pages.includes(listing.next) ? listing.next : undefined;
  const direct = isVideo(id) && directVideoId(id, applied.q.trim());
  const directLinks = direct && isVideo(id) && videoLinks(id, direct);
  const charts = doubanCharts(applied.kind, applied.group, applied.mode);
  const regions = doubanRegions(applied.kind, applied.group);
  const documentary = applied.group === 'documentary';
  const showSeriesTypes = applied.kind === 'tv' && !documentary && applied.mode === 'categories';
  const showCharts = charts.length > 1 && applied.mode !== 'list';
  const showRegions = applied.mode === 'categories' && regions.length > 1;
  const mediaName = documentary ? documentaryType
    : applied.kind === 'tv' ? seriesTypes.find(([key]) => key === applied.group) ?? seriesTypes[0]
    : media[0];
  return (
    <>
      <div className="discovery-fields">
        {id === 'douban' ? (
          <>
            <header className="discovery-media-heading">
              <div><h2 ref={mediaHeading} tabIndex={-1}>{t(mediaName[1], mediaName[2])}</h2><p>{t('来自豆瓣的片单', 'Lists from Douban')}</p></div>
              {!documentary && <Select name="view" label={t('浏览方式', 'Browse by')}
                value={applied.mode === 'list' ? 'tags' : 'charts'} options={doubanViews}
                onChange={(value) => selectDouban('view', value)} t={t} />}
            </header>
            {(showSeriesTypes || showCharts || showRegions || applied.mode === 'list') && (
              <div className="discovery-media-filters">
                {showSeriesTypes && <FilterStrip label={t('类型', 'Type')} selected={applied.group} options={seriesTypes}
                  choose={(value) => selectDouban('genre', value)} t={t} />}
                {showCharts && <FilterStrip label={t('分类', 'Chart')} selected={applied.tag} options={charts}
                  choose={(value) => selectDouban('chart', value)} t={t} />}
                {showRegions && <FilterStrip label={t('地区', 'Region')} selected={applied.category} options={regions}
                  choose={(value) => selectDouban('region', value)} t={t} />}
                {applied.mode === 'list' && (
                  <>
                    <FilterStrip label={t('地区', 'Region')} selected={applied.tagKind === 'region' ? applied.tag : '全部'} options={movieTagRegions}
                      choose={(value) => selectDouban('region', value)} t={t} />
                    <FilterStrip label={t('年代', 'Decade')} selected={applied.tagKind === 'year' ? applied.tag : '全部'} options={movieTagYears}
                      choose={(value) => selectDouban('year', value)} t={t} />
                    <FilterStrip label={t('类型', 'Genre')} selected={applied.tagKind === 'genre' ? applied.tag : '全部'} options={movieTagGenres}
                      choose={(value) => selectDouban('tagGenre', value)} t={t} />
                  </>
                )}
              </div>
            )}
          </>
        ) : (
          <><h2>{name}</h2><form className="discovery-form" onSubmit={submit} aria-label={name}>
          {id === 'tmdb' && (
            <fieldset className="discovery-filter-set">
              <legend>{t('片单', 'List selection')}</legend>
              {select('mode', t('浏览方式', 'Browse by'), views)}
              {select('kind', t('类型', 'Type'), media)}
            </fieldset>
          )}
          {id === 'acg' && select('feed', t('订阅源', 'Feed'), feeds)}
          {id === 'bangumi' &&
            select('weekday', t('播出日', 'Air day'), [
              ['', '整周', 'All week'],
              ...weekdays.map(([zh, en], i) => [String(i + 1), zh, en] as const),
            ])}
          {id === 'youtube' &&
            (status.youtubeRegions.length ? (
              select('region', t('地区', 'Region'), regionOptions)
            ) : (
              <label>
                {t('地区代码', 'Region code')}
                <input
                  name="region"
                  value={draft.region}
                  required
                  pattern="[A-Za-z]{2}"
                  maxLength={2}
                  onChange={(e) => change('region', e.target.value.toUpperCase())}
                />
              </label>
            ))}
          {id === 'tmdb' && draft.mode === 'calendar' && (
            <fieldset className="discovery-filter-set">
              <legend>{t('发行日期', 'Release dates')}</legend>
              <label>
                {t('起始日期', 'From')}
                <input
                  type="date"
                  name="from"
                  required
                  value={draft.from}
                  max={draft.to}
                  onChange={(e) => change('from', e.target.value)}
                />
              </label>
              <label>
                {t('结束日期', 'Through')}
                <input
                  type="date"
                  name="to"
                  required
                  value={draft.to}
                  min={draft.from}
                  onChange={(e) => change('to', e.target.value)}
                />
              </label>
            </fieldset>
          )}
          {showSearch && (
            <label className="discovery-wide">
              {isVideo(id)
                ? t('关键词或视频链接', 'Search term or video link')
                : actor
                  ? t('演员姓名', 'Actor name')
                  : required
                    ? t('关键词', 'Search term')
                    : t('关键词（可选）', 'Search term (optional)')}
              <input
                type="search"
                name="q"
                required={required}
                maxLength={isVideo(id) ? 2048 : actor ? 120 : 160}
                enterKeyHint="search"
                value={draft.q}
                placeholder={!required ? t('留空浏览热门内容', 'Leave blank to browse') : undefined}
                onChange={(e) => {
                  e.target.setCustomValidity('');
                  change('q', e.target.value);
                }}
              />
            </label>
          )}
          {id === 'ai' && (
            <label className="discovery-wide">
              {t('想看什么？', 'What would you like to watch?')}
              <textarea
                name="q"
                value={draft.q}
                required
                maxLength={2000}
                onChange={(e) => {
                  e.target.setCustomValidity('');
                  change('q', e.target.value);
                }}
              />
            </label>
          )}
          <button type="submit" className="primary" disabled={id === 'ai' && asking}>
            {id === 'bangumi' ? (
              <CalendarDays size={17} />
            ) : id === 'ai' ? (
              <Compass size={17} />
            ) : (
              <SearchIcon size={17} />
            )}
            {id === 'ai'
              ? t('获取推荐', 'Get recommendations')
              : showSearch && (required || draft.q.trim())
                ? t('搜索', 'Search')
                : t('浏览', 'Browse')}
          </button>
        </form></>)}
      </div>
      {listing?.fallback && <p role="status" className="discovery-route-status">{t('官方线路暂时不可用，本次日历已通过 CMLiussss 加载。', 'The official route is unavailable. This calendar loaded via CMLiussss.')}</p>}
      {results}
      {isCatalogue(id) && <RouteSettingsLink />}
      {entry?.detail && isCatalogue(id) && (
        <ProviderDetail provider={id} item={entry.detail} kind={applied.kind} close={() => void navigate(-1)} />
      )}
      {data.isError && directLinks && isVideo(id) && (
        <ExternalVideo href={directLinks.watch} provider={id} t={t} />
      )}
      {(pages.length > 0 || next) && (
        <nav className="pagination" aria-label={t('结果分页', 'Result pages')}>
          <button
            type="button"
            className="secondary"
            disabled={!pages.length}
            onClick={() => changePage(pages.slice(0, -1))}
          >
            <ArrowLeft size={16} />
            {t('上一页', 'Previous')}
          </button>
          <span>{t(`第 ${pages.length + 1} 页`, `Page ${pages.length + 1}`)}</span>
          <button
            type="button"
            className="secondary"
            disabled={!next}
            onClick={() => next && changePage([...pages, next])}
          >
            {t('下一页', 'Next')}
            <ArrowRight size={16} />
          </button>
        </nav>
      )}
      {entry?.playerFrom && player && isVideo(id) && (
        <VideoPlayer item={player} provider={id} close={() => void navigate(-1)} t={t} />
      )}
    </>
  );
}
export default function Discovery() {
  const lang = useLang();
  const t: Text = (zh, en) => (lang === 'zh' ? zh : en);
  const [params] = useSearchParams();
  const location = useLocation();
  const navigate = useNavigate();
  const heading = useRef<HTMLHeadingElement>(null);
  const tabs = useRef<HTMLElement>(null);
  const { user, permissions } = usePlugins();
  const channels = useCloudDriveChannels();
  const cloudTabs = channels.filter(({ accounts }) => accounts.length > 0);
  const drive = channels.find(({ kind }) => kind === params.get('drive'));
  const activeDrive = drive && drive.accounts.length > 0 ? drive : undefined;
  const storageKey = `lune.discovery.types.${user}`;
  const [shown, setShown] = useState(() => readDiscoverTypes(storageKey));
  const [draft, setDraft] = useState<DiscoverType[]>();
  const fromHomeShelf = location.state?.fromHomeShelf === true;
  useLayoutEffect(() => {
    if (fromHomeShelf) heading.current?.focus({ preventScroll: true });
  }, [fromHomeShelf]);
  const aiEnabled = permissions?.enabled.has('ai-recommend') === true;
  const status = useQuery({
    queryKey: ['/api/discovery/providers', user],
    queryFn: ({ signal }) => api<Status>(query('/api/discovery/providers', { expectedUser: user }), { signal }),
    staleTime: 0,
    retry: false,
  });
  const providerStatus = status.error instanceof ApiError && status.error.status < 500 ? undefined : status.data;
  const statusProblem = status.isError && (
    <Problem retry={() => void status.refetch()}>{localizedError(status.error, t)}</Problem>
  );
  const visibleProviders = providerIds.filter(
    (p) => {
      if (p === 'douban' || p === 'shortdrama') return false;
      if (p === 'ai' && !aiEnabled) return false;
      return (p !== 'netdisk' && p !== 'ai') ||
        providerStatus?.providers.some((info) => info.id === p && info.available);
    },
  );
  const usableTypes = discoverTypes.filter(({ provider }) =>
    providerStatus?.providers.some((info) => info.id === provider && info.available) &&
    (provider !== 'douban' || permissions?.enabled.has('douban-catalog')),
  );
  const preferredTypes = usableTypes.filter(({ id }) => shown.includes(id));
  const requested = params.get('provider');
  const id =
    (requested === 'douban' || requested === 'shortdrama' ? requested : visibleProviders.find((p) => p === requested)) ??
    preferredTypes[0]?.provider ??
    visibleProviders.find((p) => providerStatus?.providers.some((info) => info.id === p && info.available)) ??
    'bangumi';
  const preferred = requested ? undefined : preferredTypes[0]?.id;
  const defaultChannel = preferred === 'tv' || preferred === 'documentary' ? preferred : 'movie';
  const douban = id === 'douban' ? doubanFilters(params, defaultChannel) : undefined;
  const activeType = douban ? douban.group === 'documentary' ? 'documentary' : douban.kind : id;
  const visibleTypes = usableTypes.filter(({ id }) => shown.includes(id) || id === activeType);
  useLayoutEffect(() => {
    const nav = tabs.current;
    const selected = nav?.querySelector('a[aria-current="page"]');
    if (!nav || !selected) return;
    const frame = nav.getBoundingClientRect();
    const tab = selected.getBoundingClientRect();
    if (tab.left < frame.left) nav.scrollLeft += tab.left - frame.left;
    if (tab.right > frame.right) nav.scrollLeft += tab.right - frame.right;
  }, [activeType, activeDrive?.kind, cloudTabs.length, visibleTypes.length, visibleProviders.length]);
  const saved = location.state?.discovery as DiscoveryHistory | undefined;
  const entry = saved?.provider === id ? saved : undefined;
  function saveTypes() {
    if (!draft) return;
    setShown(draft);
    try {
      localStorage.setItem(storageKey, JSON.stringify({ visible: draft }));
    } catch {
      // Keep the selection for the current visit.
    }
    setDraft(undefined);
    if (allTypes.some((type) => type === activeType && !draft.includes(type)))
      void navigate('/discover', { replace: true, state: { fromHomeShelf } });
  }
  function backHome(event: MouseEvent<HTMLAnchorElement>) {
    if (!fromHomeShelf || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    void navigate(-1);
  }
  return (
    <section className="discovery-page">
      <header className="discovery-heading">
        <div>
          <Link to="/" onClick={backHome} className="discovery-home">
            <ArrowLeft size={16} aria-hidden />{t('返回首页', 'Back to home')}
          </Link>
          <h1 ref={heading} tabIndex={-1}>{t('发现', 'Discover')}</h1>
        </div>
        <Button className="secondary" aria-haspopup="dialog" onPress={() => setDraft(shown)}>
          <Settings2 size={17} aria-hidden />{t('页面设置', 'Page settings')}
        </Button>
      </header>
      <nav ref={tabs} className="discovery-nav" aria-label={t('内容服务', 'Content providers')}>
        {visibleTypes.map((item) => (
          <Link key={item.id} to={query('/discover', {
            provider: item.provider,
            kind: item.provider === 'douban' ? item.id === 'movie' ? 'movie' : 'tv' : undefined,
            genre: item.id === 'documentary' ? 'documentary' : undefined,
          })}
            replace={fromHomeShelf} state={{ fromHomeShelf }} aria-current={!activeDrive && item.id === activeType ? 'page' : undefined}>
            {t(item.zh, item.en)}
          </Link>
        ))}
        {visibleProviders.map((p) => (
          <Link key={p} to={query('/discover', { provider: p })} replace={fromHomeShelf} state={{ fromHomeShelf }} aria-current={!activeDrive && p === id ? 'page' : undefined}>
            {t(names[p][0], names[p][1])}
          </Link>
        ))}
        {cloudTabs.map(({ kind }) => (
          <Link key={kind} to={cloudDriveDestination(kind)} replace={fromHomeShelf} state={{ fromHomeShelf }} aria-current={kind === activeDrive?.kind ? 'page' : undefined}>
            {t(...cloudDriveNames[kind])}
          </Link>
        ))}
      </nav>
      {draft && (
        <IdentityDialog title={t('发现页面设置', 'Discover page settings')} onDismiss={() => setDraft(undefined)}>
          <fieldset className="discovery-type-settings">
            <legend>{t('显示分类', 'Show categories')}</legend>
            {discoverTypes.map(({ id, zh, en }) => (
              <label key={id}>
                <input type="checkbox" checked={draft.includes(id)}
                  onChange={(e) => setDraft(e.target.checked ? [...draft, id] : draft.filter((type) => type !== id))} />
                {t(zh, en)}
              </label>
            ))}
          </fieldset>
          <div className="discovery-settings-actions">
            <Button className="primary" onPress={saveTypes}>{t('保存', 'Save')}</Button>
            <Button className="secondary" onPress={() => setDraft(undefined)}>{t('取消', 'Cancel')}</Button>
          </div>
        </IdentityDialog>
      )}
      {activeDrive ? (
        <Suspense fallback={<Waiting />}>
          <CloudLibrary key={`${user}:${activeDrive.kind}`} kind={activeDrive.kind} embedded
            availableInstanceIds={activeDrive.accounts.map(({ id }) => id)} />
        </Suspense>
      ) : drive?.checking ? (
        <Waiting />
      ) : status.isPending ? (
        <DiscoveryListSkeleton provider={id} t={t} />
      ) : !providerStatus ? (
        statusProblem
      ) : (
        <>
          <Browser
            key={`${user}:${id}:${id === 'douban' ? '' : entry?.playerFrom ?? entry?.detail?.from ?? location.key}`}
            id={id}
            defaultChannel={defaultChannel}
            entry={entry}
            status={providerStatus}
            t={t}
            lang={lang}
          />
          {statusProblem}
        </>
      )}
    </section>
  );
}
