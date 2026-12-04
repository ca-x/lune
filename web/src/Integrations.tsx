import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, type RefObject, type FormEvent, type ReactNode } from 'react';
import { Link, useLocation, useNavigate } from 'react-router-dom';
import './integrations.css';
import { Problem, Waiting } from './ui';
import { ListSkeleton } from './ListSkeleton';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowLeft,
  AudioLines,
  ChevronRight,
  Clapperboard,
  Copy,
  Film,
  FolderOpen,
  RadioTower,
  TvMinimalPlay,
  Library,
  Monitor,
  QrCode,
  Search,
} from 'lucide-react';
import { useText } from './preferences';
import { client, type Session } from './api';
import IdentityDialog from './IdentityDialog';
import { useEnabledSourceKeys, usePlugins } from './plugins';
import { isLocalOnlyHost } from './tvboxAddress';

const TVBoxQr = lazy(() => import('./TVBoxQr'));

type Site = { id: string; name: string };
type Item = Site & {
  kind: string | null;
  media: string | null;
  folder: boolean;
  year: number | null;
  minutes: number | null;
};
type Page = { items: Item[]; total: number };
type Detail = Item & { overview: string | null; genres: string[] };
type Track = {
  index: number;
  title: string | null;
  language: string | null;
  codec: string | null;
  default: boolean;
};
type Status = { enabled: boolean; sites: Site[]; config_path: string; config_url: string | null };
type Text = (zh: string, en: string) => string;

class HttpError extends Error {
  constructor(readonly status: number) {
    super(String(status));
  }
}

async function read<T>(path: string, signal?: AbortSignal, token?: string): Promise<T> {
  const controller = new AbortController();
  const cancel = () => controller.abort();
  let timedOut = false;
  const timer = window.setTimeout(() => {
    timedOut = true;
    cancel();
  }, 20_000);
  if (signal?.aborted) cancel();
  signal?.addEventListener('abort', cancel, { once: true });
  try {
    const result = await fetch(path, {
      credentials: 'same-origin',
      redirect: 'error',
      cache: 'no-store',
      signal: controller.signal,
      headers: token ? { Authorization: `Bearer ${token}` } : undefined,
    });
    if (!result.ok) throw new HttpError(result.status);
    return await result.json();
  } catch (error) {
    if (timedOut) throw new DOMException('Request timed out', 'TimeoutError');
    throw error;
  } finally {
    window.clearTimeout(timer);
    signal?.removeEventListener('abort', cancel);
  }
}

function useResource<T>(path: string, sourceKeys?: readonly string[]) {
  const { user } = usePlugins();
  return useQuery({
    queryKey: ['integrations', path, user, sourceKeys],
    queryFn: ({ signal }) => read<T>(path, signal),
    retry: false,
    networkMode: 'always',
  });
}

function Feedback({
  error,
  retry,
  device = false,
}: {
  error?: unknown;
  retry?: () => void;
  device?: boolean;
}) {
  const t = useText();
  if (!error) return <Waiting>{t('正在连接媒体服务…', 'Connecting to the media server…')}</Waiting>;
  const status = error instanceof HttpError ? error.status : 0;
  let message = t('连接失败，请稍后重试。', 'Connection failed. Try again in a moment.');
  if (status === 401)
    message = device
      ? t('设备令牌无效或已更换。', 'The device token is invalid or has changed.')
      : t('登录已过期，请重新登录。', 'Your session expired. Sign in again.');
  if (status === 403) message = t('此来源不可用。', 'This source is unavailable.');
  if (status >= 500)
    message = t(
      '媒体服务未能响应，请检查来源配置。',
      'The media server did not respond. Check the source settings.',
    );
  if (error instanceof DOMException && error.name === 'TimeoutError')
    message = t('媒体服务响应超时，请重试。', 'The media server took too long to respond. Try again.');
  return <Problem retry={retry}>{message}</Problem>;
}

function Empty({ title, hint, device = false, action }: { title: string; hint?: string; device?: boolean; action?: ReactNode }) {
  const Icon = device ? Monitor : Library;
  return (
    <div className="empty">
      <span className="empty-mark" aria-hidden>
        <Icon size={26} />
      </span>
      <div>
        <h2>{title}</h2>
        {hint && <p>{hint}</p>}
        {action}
      </div>
    </div>
  );
}

function SearchBox({ value, submit }: { value: string; submit: (value: string) => void }) {
  const t = useText();
  const input = useRef<HTMLInputElement>(null);
  const composing = useRef(false);
  function search(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const term = input.current?.value.trim();
    if (composing.current || !term) return;
    submit(term);
    if (window.matchMedia('(pointer: coarse)').matches) input.current?.blur();
  }
  return (
    <form role="search" className="search-box" onSubmit={search}>
      <Search size={18} aria-hidden />
      <input
        ref={input}
        type="search"
        enterKeyHint="search"
        autoCapitalize="none"
        onCompositionStart={() => {
          composing.current = true;
        }}
        onCompositionEnd={() => {
          composing.current = false;
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229))
            e.preventDefault();
        }}
        name="q"
        key={value}
        defaultValue={value}
        maxLength={200}
        required
        aria-label={t('搜索片名', 'Search titles')}
        placeholder={t('搜索片名…', 'Search titles…')}
      />
      <button aria-label={t('提交搜索', 'Submit search')}>
        <ChevronRight size={20} />
      </button>
    </form>
  );
}

function description(item: Item, t: Text) {
  const names: Record<string, string> = {
    Movie: t('电影', 'Movie'),
    Series: t('剧集', 'Series'),
    Season: t('季', 'Season'),
    Episode: t('单集', 'Episode'),
    MusicAlbum: t('专辑', 'Album'),
    MusicArtist: t('艺人', 'Artist'),
    Audio: t('音频', 'Audio'),
    MusicVideo: t('音乐视频', 'Music video'),
  };
  const name = names[item.kind ?? ''] ?? (item.folder ? t('文件夹', 'Folder') : t('媒体', 'Media'));
  return [name, item.year, item.minutes ? t(`${item.minutes} 分钟`, `${item.minutes} min`) : '']
    .filter(Boolean)
    .join(' · ');
}

function Player({ base, item }: { base: string; item: Item }) {
  const t = useText();
  const tracks = useResource<Track[]>(`${base}/audio`);
  const [track, setTrack] = useState('');
  const [failed, setFailed] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const media = useRef<HTMLMediaElement | null>(null);
  const resume = useRef<{ time: number; playing: boolean } | null>(null);
  const stream = `${base}/stream${track ? `?audio=${track}` : ''}`;
  useEffect(() => {
    const element = media.current;
    if (!element) return;
    element.src = stream;
    return () => {
      element.pause();
      element.removeAttribute('src');
      element.load();
    };
  }, [stream]);
  function savePosition() {
    if (media.current)
      resume.current = { time: media.current.currentTime, playing: !media.current.paused };
  }
  function loadTrack(element: HTMLMediaElement) {
    const position = resume.current;
    resume.current = null;
    if (position && Number.isFinite(element.duration)) {
      element.currentTime = Math.min(position.time, element.duration);
      if (position.playing) void element.play().catch(() => {});
    }
  }
  const Media = item.media === 'Audio' || item.kind === 'Audio' ? 'audio' : 'video';
  const playable =
    ['Audio', 'Video'].includes(item.media ?? '') ||
    ['Audio', 'Movie', 'Episode', 'MusicVideo', 'Video'].includes(item.kind ?? '');
  if (!playable) return <p>{t('此条目没有可播放的媒体。', 'This item has no playable media.')}</p>;
  return (
    <>
      <Media
        key={track}
        ref={(element) => {
          media.current = element;
        }}
        controls
        playsInline
        preload="metadata"
        aria-label={item.name}
        onLoadedMetadata={(e) => loadTrack(e.currentTarget)}
        onWaiting={() => setWaiting(true)}
        onCanPlay={() => setWaiting(false)}
        onPlaying={() => setWaiting(false)}
        onPause={() => setWaiting(false)}
        onError={() => {
          setFailed(true);
          setWaiting(false);
        }}
      />
      {waiting && !failed && <Waiting>{t('正在缓冲…', 'Buffering…')}</Waiting>}
      {failed && (
        <Problem
          retry={() => {
            savePosition();
            setFailed(false);
            setWaiting(true);
            media.current?.load();
          }}
        >
          {t(
            '暂时无法播放。请检查连接或媒体格式。',
            'Playback failed. Check your connection or the media format.',
          )}
        </Problem>
      )}
      {Media === 'video' && !!tracks.data?.length && (
        <label className="int-label">
          <span id="int-audio-label">{t('音轨', 'Audio track')}</span>
          <select
            aria-labelledby="int-audio-label"
            value={track}
            onChange={(e) => {
              savePosition();
              setTrack(e.target.value);
              setFailed(false);
            }}
          >
            <option value="">{t('原始音轨', 'Original audio')}</option>
            {tracks.data.map((a) => (
              <option key={a.index} value={a.index}>
                {a.title ||
                  [a.language, a.codec].filter(Boolean).join(' · ') ||
                  t(`音轨 ${a.index}`, `Track ${a.index}`)}
              </option>
            ))}
          </select>
        </label>
      )}
      {tracks.isError && <Feedback error={tracks.error} retry={tracks.refetch} />}
    </>
  );
}

function ItemDetail({
  base,
  item,
  close,
  heading,
}: {
  base: string;
  item: Item;
  close: () => void;
  heading: RefObject<HTMLHeadingElement | null>;
}) {
  const t = useText();
  const path = `${base}/items/${encodeURIComponent(item.id)}`;
  const detail = useResource<Detail>(path);
  return (
    <section className="int-section">
      <button className="back int-back" onClick={close}>
        <ArrowLeft size={16} />
        {t('返回列表', 'Back to list')}
      </button>
      <h2 className="int-detail-title" tabIndex={-1} ref={heading}>
        {item.name}
      </h2>
      {detail.data ? (
        <>
          <p>{[description(detail.data, t), ...detail.data.genres].join(' · ')}</p>
          <Player base={path} item={detail.data} />
          {detail.data.overview && <p className="int-overview">{detail.data.overview}</p>}
        </>
      ) : (
        <Feedback error={detail.error} retry={detail.refetch} />
      )}
    </section>
  );
}

type BrowsePosition = { source: string; folders: Item[]; term: string; page: number; selected?: Item };
function Browser({
  position,
  go,
  back,
}: {
  position: BrowsePosition;
  go: (next: BrowsePosition) => void;
  back: () => void;
}) {
  const t = useText();
  const { source, folders, term, page, selected } = position;
  const heading = useRef<HTMLHeadingElement>(null);
  const lastSelection = useRef<string | undefined>(undefined);
  const results = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (selected) heading.current?.focus({ preventScroll: true });
    else if (lastSelection.current) {
      results.current
        ?.querySelector<HTMLButtonElement>(`[data-item="${CSS.escape(lastSelection.current)}"]`)
        ?.focus({ preventScroll: true });
    }
    lastSelection.current = selected?.id;
  }, [selected?.id]);
  const base = `/api/emby/${encodeURIComponent(source)}`;
  const folder = folders.at(-1);
  const views = !folder && !term;
  const size = 30;
  const params = new URLSearchParams({ start: String(page * size), limit: String(size) });
  if (term) params.set('q', term);
  if (folder) params.set('parent', folder.id);
  const list = useResource<Page>(
    views ? `${base}/views` : `${base}/${term ? 'search' : 'items'}?${params}`,
  );
  function find(value: string) {
    if (value === term && page === 0) {
      void list.refetch();
      return;
    }
    go({ ...position, page: 0, term: value });
  }
  function enter(item: Item) {
    go(
      item.folder
        ? { ...position, folders: [...folders, item], term: '', page: 0 }
        : { ...position, selected: item },
    );
  }
  if (selected) return <ItemDetail base={base} item={selected} close={back} heading={heading} />;
  return (
    <section className="int-section">
      {folders.length > 0 && (
        <nav className="int-crumbs" aria-label={t('媒体库路径', 'Library path')}>
          <button onClick={() => go({ source, folders: [], term: '', page: 0 })}>
            {t('媒体库', 'Libraries')}
          </button>
          {folders.map((f, i) => (
            <span key={f.id}>
              <ChevronRight size={14} aria-hidden />
              <button
                aria-current={i === folders.length - 1 && !term ? 'location' : undefined}
                onClick={() => go({ source, folders: folders.slice(0, i + 1), term: '', page: 0 })}
              >
                {f.name}
              </button>
            </span>
          ))}
        </nav>
      )}
      <div className="int-bar">
        <h2>
          {term
            ? t(`“${term}”的结果`, `Results for “${term}”`)
            : (folder?.name ?? t('媒体库', 'Libraries'))}
        </h2>
        <SearchBox value={term} submit={find} />
      </div>
      {term && (
        <button className="text-action int-back" onClick={() => find('')}>
          <ArrowLeft size={15} />
          {t('结束搜索', 'Clear search')}
        </button>
      )}
      {list.data && list.isError && <Feedback error={list.error} retry={list.refetch} />}
      {list.isPending ? (
        <ListSkeleton className={views ? 'int-list int-libraries' : 'int-list'} />
      ) : !list.data ? (
        <Feedback error={list.error} retry={list.refetch} />
      ) : (
        <>
          {list.data.items.length ? (
            <ul className={views ? 'int-list int-libraries' : 'int-list'} ref={results}>
              {list.data.items.map((item) => {
                const Icon = item.folder ? FolderOpen : item.media === 'Audio' ? AudioLines : Film;
                return (
                  <li key={item.id}>
                    <button data-item={item.id} onClick={() => enter(item)}>
                      <span className="int-item-mark" aria-hidden>
                        <Icon size={23} />
                      </span>
                      <span>
                        <strong>{item.name}</strong>
                        {!views && <small>{description(item, t)}</small>}
                      </span>
                      <ChevronRight size={16} aria-hidden />
                    </button>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p role="status">
              {term
                ? t('没有找到匹配的片名。', 'No matching titles.')
                : t('此处暂无内容。', 'There is nothing here yet.')}
            </p>
          )}
          {!views && (page > 0 || list.data.total > size) && (
            <div className="int-pager">
              <button
                className="secondary"
                disabled={page === 0}
                onClick={() => go({ ...position, page: page - 1 })}
              >
                {t('上一页', 'Previous')}
              </button>
              <span>
                {page + 1} / {Math.max(1, Math.ceil(list.data.total / size))}
              </span>
              <button
                className="secondary"
                disabled={(page + 1) * size >= list.data.total}
                onClick={() => go({ ...position, page: page + 1 })}
              >
                {t('下一页', 'Next')}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

function Emby() {
  const t = useText();
  const allowed = useEnabledSourceKeys('emby');
  const { list, permissions, user } = usePlugins();
  if (list.isError)
    return (
      <Problem retry={list.refetch}>
        {t('未能获取可用的 Emby 服务器，请重试。', 'Could not load your Emby servers. Try again.')}
      </Problem>
    );
  if (!allowed)
    return <ListSkeleton label={t('正在确认可用的 Emby 服务器…', 'Checking available Emby servers…')} />;
  if (!allowed.size && permissions?.emby.available)
    return (
      <section className="int-section">
        <Empty title={t('Emby 服务器均已停用', 'All Emby servers are off')} />
        <Link className="text-action" to="/plugins">
          {t('查看插件设置', 'View plugin settings')}
        </Link>
      </section>
    );
  if (!allowed.size) return <NoEmbyServers />;
  return <EmbyServers key={user} user={user} allowed={allowed} />;
}

function NoEmbyServers() {
  const t = useText();
  return (
    <Empty
      title={t('尚未连接 Emby', 'No Emby servers connected')}
      hint={t(
        '请管理员在站点配置中添加 Emby 服务器、用户 ID 和 API 密钥。',
        'Ask your administrator to add an Emby server, user ID and API key in site settings.',
      )}
    />
  );
}

function EmbyServers({ user, allowed }: { user: string; allowed: ReadonlySet<string> }) {
  const t = useText();
  const list = useResource<Site[]>('/api/emby/sources', [...allowed].sort());
  const location = useLocation();
  const navigate = useNavigate();
  const saved: BrowsePosition | undefined =
    location.state?.embyUser === user ? location.state.emby : undefined;
  function go(position: BrowsePosition, replace = false) {
    navigate(
      { pathname: location.pathname, search: location.search },
      {
        state: { ...location.state, embyUser: user, emby: position },
        replace,
        preventScrollReset: true,
      },
    );
  }
  if (list.isPending) return <ListSkeleton className="int-list int-libraries" />;
  if (!list.data) return <Feedback error={list.error} retry={list.refetch} />;
  const visible = list.data.filter((server) => allowed.has(server.id));
  if (!visible.length) return <NoEmbyServers />;
  const source = visible.find((s) => s.id === saved?.source)?.id ?? visible[0].id;
  return (
    <>
      <label className="int-server int-label">
        <span id="int-server-label">
          <RadioTower size={16} aria-hidden /> {t('服务器', 'Server')}
        </span>
        <select
          aria-labelledby="int-server-label"
          value={source}
          onChange={(e) => go({ source: e.target.value, folders: [], term: '', page: 0 })}
        >
          {visible.map((s) => (
            <option key={s.id} value={s.id}>
              {s.name}
            </option>
          ))}
        </select>
      </label>
      <Browser
        key={source}
        position={saved?.source === source ? saved : { source, folders: [], term: '', page: 0 }}
        go={go}
        back={() => {
          if (window.history.state?.idx > 0) navigate(-1);
          else if (saved) go({ ...saved, selected: undefined }, true);
        }}
      />
    </>
  );
}

type Hit = { vod_id: string | number; vod_name: string; vod_remarks?: string; vod_year?: string };
function Preview({ sites, token }: { sites: Site[]; token: string }) {
  const t = useText();
  const [source, setSource] = useState(sites[0]?.id ?? '');
  const [term, setTerm] = useState('');
  const [results, setResults] = useState<Hit[]>();
  const [error, setError] = useState<unknown>();
  const [busy, setBusy] = useState(false);
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);
  async function find(value: string) {
    pending.current?.abort();
    const request = new AbortController();
    pending.current = request;
    if (value !== term) setResults(undefined);
    setTerm(value);
    setBusy(true);
    setError(undefined);
    try {
      const params = new URLSearchParams({ source, wd: value });
      const data = await read<{ list: Hit[] }>(`/api/tvbox/search?${params}`, request.signal, token);
      if (!request.signal.aborted) setResults(data.list);
    } catch (err) {
      if (!request.signal.aborted) setError(err);
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  if (!sites.length)
    return <p>{t('请管理员添加至少一个 CMS 来源。', 'Ask your administrator to add a CMS source.')}</p>;
  return (
    <section className="int-section">
      <h2>{t('测试设备搜索', 'Test device search')}</h2>
      <div className="int-bar">
        <label className="int-label">
          <span id="int-site-label">{t('来源', 'Source')}</span>
          <select
            aria-labelledby="int-site-label"
            value={source}
            onChange={(e) => {
              pending.current?.abort();
              setSource(e.target.value);
              setResults(undefined);
              setError(undefined);
              setTerm('');
              setBusy(false);
            }}
          >
            {sites.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
        <SearchBox value={term} submit={find} />
      </div>
      {busy && !results && <ListSkeleton className="int-list" label={t('正在搜索…', 'Searching…')} />}
      {!!error && <Feedback error={error} device retry={() => void find(term)} />}
      {results &&
        (results.length ? (
          <ul className="int-list">
            {results.map((hit, i) => (
              <li key={`${hit.vod_id}-${i}`}>
                <div>
                  <Clapperboard size={18} aria-hidden />
                  <span>
                    <strong>{hit.vod_name}</strong>
                    <small>{[hit.vod_year, hit.vod_remarks].filter(Boolean).join(' · ')}</small>
                  </span>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p role="status">{t('没有找到匹配的片名。', 'No matching titles.')}</p>
        ))}
    </section>
  );
}

function TVBox() {
  const t = useText();
  const owner = client.getQueryData<Session>(["/api/session"])?.role === "owner";
  const settings = <Link className="secondary" to="/admin?section=tvbox">{t("设置电视订阅", "TVBox settings")}</Link>;
  const { user, list: plugins, permissions } = usePlugins();
  const allowed = permissions?.playback.keys;
  const result = useResource<Status>('/api/tvbox/status', allowed && [...allowed].sort());
  const status = result.data;
  const config = status?.config_url ?? status?.config_path;
  const [pair, setPair] = useState<{ token: string; config: string; user: string }>();
  const token = pair && pair.config === config && pair.user === user ? pair.token : '';
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const [copyState, setCopyState] = useState<'idle' | 'copied' | 'manual'>('idle');
  const [showQr, setShowQr] = useState(false);
  const link = useRef<HTMLInputElement>(null);
  const copyButton = useRef<HTMLButtonElement>(null);
  const verification = useRef<AbortController | null>(null);
  function selectAddress() {
    link.current?.focus({ preventScroll: true });
    link.current?.select();
  }
  useEffect(() => () => verification.current?.abort(), []);
  useEffect(() => {
    if (pair) copyButton.current?.focus({ preventScroll: true });
  }, [pair]);
  useLayoutEffect(() => {
    if (copyState === 'manual') selectAddress();
  }, [copyState]);
  async function verify(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!config) return;
    const submitted = String(new FormData(e.currentTarget).get('token') || '').trim();
    verification.current?.abort();
    const request = new AbortController();
    verification.current = request;
    setError(undefined);
    setBusy(true);
    setCopyState('idle');
    setShowQr(false);
    try {
      await read('/api/tvbox/config', request.signal, submitted);
      if (!request.signal.aborted) setPair({ token: submitted, config, user });
    } catch (err) {
      if (!request.signal.aborted) setError(err);
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }
  if (!allowed) return <Feedback error={plugins.error} retry={plugins.refetch} />;
  if (!status || result.isError) return <Feedback error={result.error} retry={result.refetch} />;
  if (!status.enabled || !config)
    return (
      <Empty
        device
        title={t('电视订阅尚未启用', 'TVBox subscription is off')}
        action={owner ? settings : undefined}
        hint={owner ? t('启用电视订阅后，可在此连接电视或机顶盒。', 'Enable TVBox subscription to connect a TV or streaming box here.') : t(
          '请管理员启用 TVBox，并设置设备令牌和设备可访问的站点地址。',
          'Ask your administrator to enable TVBox and set a device token and a site URL your device can reach.',
        )}
      />
    );
  const sites = status.sites.filter(site => allowed.has(site.id));
  const url = new URL(config, location.origin);
  const localOnly = isLocalOnlyHost(url.hostname);
  if (token) url.searchParams.set('token', token);
  async function copy() {
    try {
      await navigator.clipboard.writeText(url.href);
      setCopyState('copied');
    } catch {
      if (copyState === 'manual') selectAddress();
      else setCopyState('manual');
    }
  }
  return (
    <>
      <section className="int-section int-pair">
        <h2>
          <TvMinimalPlay size={28} aria-hidden />
          {t('连接设备', 'Connect a device')}
        </h2>
        {owner && settings}
        <dl className="int-tv-address">
          <dt>{t('电视访问地址', 'Address used by the TV')}</dt>
          <dd>{url.origin}</dd>
        </dl>
        {localOnly ? <p className="int-address-warning">{t(
          '这台设备之外无法访问此地址。请在电视订阅设置中改用电视可访问的局域网 IP 或域名。',
          'This address only works on this device. In TVBox settings, use a LAN IP or hostname the TV can reach.',
        )}</p> : <p>{t(
          '在局域网内使用时，请让电视和手机连接同一网络。',
          'For a LAN connection, keep your TV and phone on the same network.',
        )}</p>}
        {!token ? (
          <>
            <p>
              {t(
                '输入管理员提供的设备令牌，获取 TVBox 配置地址。',
                'Enter the device token from your administrator to get the TVBox configuration URL.',
              )}
            </p>
            <form className="int-controls" aria-busy={busy} onSubmit={verify}>
              <label className="int-label">
                {t('设备令牌', 'Device token')}
                <input
                  name="token"
                  enterKeyHint="go"
                  autoCapitalize="none"
                  autoCorrect="off"
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  required
                  maxLength={160}
                  disabled={busy}
                />
              </label>
              <button className="primary" disabled={busy}>
                {busy ? t('正在验证…', 'Verifying…') : t('验证令牌', 'Verify token')}
              </button>
            </form>
            {!!error && <Feedback error={error} device />}
          </>
        ) : (
          <>
            <p>
              {t(
                '将此私人地址粘贴到 TVBox 的「配置地址」。',
                'Paste this private URL into the configuration field in TVBox.',
              )}
            </p>
            <div className="int-controls">
              <label className="int-label int-grow">
                {t('配置地址', 'Configuration URL')}
                <input
                  ref={link}
                  value={url.href}
                  readOnly
                  type={copyState === 'manual' ? 'text' : 'password'}
                  onFocus={(e) => e.currentTarget.select()}
                />
              </label>
              <button ref={copyButton} type="button" className="secondary" onClick={copy}>
                <Copy size={15} aria-hidden="true" />
                {t('复制地址', 'Copy URL')}
              </button>
              <button type="button" className="secondary" aria-haspopup="dialog" onClick={() => setShowQr(true)}>
                <QrCode size={15} aria-hidden="true" />
                {t('显示二维码', 'Show QR code')}
              </button>
            </div>
            {showQr && <IdentityDialog title={t('TVBox 订阅二维码', 'TVBox subscription QR code')}
              className="int-tv-qr" onDismiss={() => setShowQr(false)}>
              <p>{t(
                '用手机扫描获取地址。支持扫码导入的客户端也可直接使用。',
                'Scan with your phone to get the URL, or import it with a TVBox client that supports scanning.',
              )}</p>
              <Suspense fallback={<Waiting />}><TVBoxQr address={url.href} /></Suspense>
            </IdentityDialog>}
            {copyState !== 'idle' && (
              <p role="status">
                {copyState === 'copied'
                  ? t('地址已复制。', 'URL copied.')
                  : t(
                      '地址已选中，请使用系统复制命令。',
                      'The URL is selected. Use your system copy command.',
                    )}
              </p>
            )}
            <button
              className="text-action int-back"
              onClick={() => {
                setPair(undefined);
                setCopyState('idle');
                setShowQr(false);
              }}
            >
              {t('清除本页令牌', 'Clear token from this page')}
            </button>
          </>
        )}
      </section>
      {!!sites.length && !token && (
        <section className="int-sources">
          <h2>{t('可用来源', 'Available sources')}</h2>
          <ul>
            {sites.map((site) => (
              <li key={site.id}>
                <RadioTower size={15} aria-hidden />
                {site.name}
              </li>
            ))}
          </ul>
        </section>
      )}
      {token && <Preview key={JSON.stringify(sites.map(site => site.id))} sites={sites} token={token} />}
    </>
  );
}

export default function Integrations() {
  const t = useText();
  const device = location.pathname.replace(/\/+$/, '') === '/tvbox';
  return (
    <div className={device ? 'lune-int int-device' : 'lune-int int-emby'}>
      <header className="page-intro">
        <h1>{device ? 'TVBox' : t('Emby 媒体库', 'Emby library')}</h1>
      </header>
      {device ? <TVBox /> : <Emby />}
    </div>
  );
}
