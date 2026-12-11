import { useEffect, useRef, useState, type FormEvent, type RefObject } from 'react';
import { useSearchParams } from 'react-router-dom';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  Clapperboard,
  Copy,
  Headphones,
  KeyRound,
  Plus,
  RefreshCw,
  Maximize,
  MessageCircle,
  Mic,
  MicOff,
  Monitor,
  Users,
} from 'lucide-react';
import { useLang } from './preferences';
import { ListSkeleton } from './ListSkeleton';
import { Empty } from './ui';

const base = '/api/watch-room';
const roomPath = (id: string) => `${base}/rooms/${encodeURIComponent(id)}`;
type Translate = (zh: string, en: string) => string;
function useRoomText(): Translate {
  const lang = useLang();
  return (zh, en) => (lang === 'zh' ? zh : en);
}
type Settings = { enabled: boolean; admin: boolean; externalConfigured: boolean; externalPageUrl?: string };
type Peer = { id: string; name: string; isHost: boolean; mic: boolean; screen: boolean };
type Presence = { host: string; peers: Peer[] };
type Playback = { url: string; title: string; position: number; playing: boolean };
type Timeline = Playback & { received: number };
type Chat = { id: number; name: string; text: string; time: number };
type Snapshot = Presence & {
  type: 'snapshot';
  self: string;
  name: string;
  chat: Chat[];
  playback: Playback;
  iceServers: RTCIceServer[];
};
type Channel = 'voice' | 'screen';
type Signal = { type: 'offer' | 'answer'; sdp: string } | { type: 'ice'; candidate: RTCIceCandidateInit };
type Relay = { type: 'signal'; from: string; call: string; channel: Channel; data: Signal };
type ServerEvent =
  | Snapshot
  | Relay
  | { type: 'heartbeat' }
  | (Presence & { type: 'peers' })
  | { type: 'playback'; playback: Playback }
  | { type: 'chat'; message: Chat }
  | { type: 'error'; code: string };
type Send = (frame: object) => boolean;
const messages: Record<string, [string, string]> = {
  rooms_disabled: [
    '观影室已关闭，请联系站点管理员。',
    'Watch rooms are disabled. Contact your site administrator.',
  ],
  room_missing: [
    '邀请对应的房间已过期或不存在。',
    'This invitation has expired or the room no longer exists.',
  ],
  admission_required: ['此房间需要入室密码。', 'This room requires a room password.'],
  incorrect_room_secret: ['入室密码不正确，请重试。', 'Incorrect room password. Try again.'],
  invalid_room_secret: ['入室密码最多 128 个字符。', 'Use up to 128 characters for the room password.'],
  admission_busy: ['尝试次数过多，请在一分钟后重试。', 'Too many attempts. Try again in a minute.'],
  room_closed: ['房主已结束本次观影。', 'The host has closed this room.'],
  room_full: ['房间已满。请稍后重试。', 'This room is full. Try again later.'],
  room_limit: ['已达到房间数量上限。请先关闭不用的房间。', 'Room limit reached. Close an unused room first.'],
  replaced: ['此账号已在另一个窗口进入房间。', 'Your account joined this room in another window.'],
  invalid_name: ['请输入 1 至 80 个字符的房间名。', 'Enter a room name of 1 to 80 characters.'],
  invalid_invite: ['请输入此站点的邀请码或邀请链接。', 'Enter a room code or an invite link from this site.'],
  invalid_chat: ['消息需为 1 至 1,000 个字符。', 'Messages must contain 1 to 1,000 characters.'],
  invalid_playback: [
    '请输入可播放的 HTTP(S) 视频地址或本站播放页链接。',
    'Enter an HTTP(S) video URL or a player link from this site.',
  ],
  host_only: ['此操作仅限房主。', 'Only the host can do that.'],
  rate_limit: ['操作过于频繁，请稍后重新加入。', 'Too many actions. Rejoin in a moment.'],
  denied: ['登录已过期或没有访问权限。', 'Sign in again or check your access.'],
  capture: [
    '无法采集媒体。请检查所选设备、浏览器权限和 HTTPS 连接。',
    'Could not capture media. Check your device, browser permissions and HTTPS connection.',
  ],
  rtc: [
    '媒体连接失败。请检查网络和站点的 TURN 配置。',
    'The media connection failed. Check your network and the site’s TURN settings.',
  ],
  request: ['请求失败，请检查网络后重试。', 'Request failed. Check your connection and try again.'],
};
function explain(code: string, t: Translate) {
  return t(...(messages[code] || messages.request));
}
async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const res = await fetch(path, { credentials: 'same-origin', ...options });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(res.status === 401 || res.status === 403 ? 'denied' : data.error || 'request');
  return data;
}
function codeOf(e: unknown) {
  return e instanceof Error && e.message in messages ? e.message : 'request';
}
function inviteCode(input: string) {
  let id = input.trim();
  if (!/^[0-9a-f]{32}$/.test(id)) {
    try {
      const url = new URL(id, location.origin);
      id =
        url.origin === location.origin && url.pathname === '/watch-room'
          ? url.searchParams.get('room') || ''
          : '';
    } catch {
      return '';
    }
  }
  return /^[0-9a-f]{32}$/.test(id) ? id : '';
}
function mediaUrl(raw: string) {
  const url = new URL(raw, location.origin);
  if (
    !['http:', 'https:'].includes(url.protocol) ||
    url.username ||
    url.password ||
    !raw.trim() ||
    url.href.length > 4096
  )
    throw new Error('invalid_playback');
  return url;
}

const screenPresets = {
  smooth: { width: 1280, height: 720, frameRate: 15 },
  hd: { width: 1920, height: 1080, frameRate: 30 },
  ultra: { width: 2560, height: 1440, frameRate: 30 },
};
type ScreenQuality = keyof typeof screenPresets;
async function captureScreen(quality: ScreenQuality) {
  const devices = navigator.mediaDevices;
  const supported = devices.getSupportedConstraints?.() || {};
  const preset = screenPresets[quality];
  const preferred: MediaTrackConstraints = {},
    limits: MediaTrackConstraints = {};
  for (const property of ['width', 'height', 'frameRate'] as const) {
    if (supported[property]) {
      preferred[property] = { ideal: preset[property] };
      limits[property] = { max: preset[property], ideal: preset[property] };
    }
  }
  // Let the user choose any surface, then constrain the selected track. Browsers
  // may deliver a smaller surface or decline to scale it at all.
  const stream = await devices.getDisplayMedia({ video: preferred, audio: true });
  const [track] = stream.getVideoTracks();
  if (track?.applyConstraints && Object.keys(limits).length) {
    await track.applyConstraints(limits).catch(() => {});
  }
  return stream;
}

// Each capture has a single sender. Separate calls let both microphones and screen audio
// coexist without offer collisions, and allow stopping a capture without renegotiation.
type Call = {
  pc: RTCPeerConnection;
  peer: string;
  channel: Channel;
  outgoing: boolean;
  published: boolean;
  pending: RTCIceCandidateInit[];
  chain: Promise<void>;
};
class RoomMedia {
  readonly calls = new Map<string, Call>();
  mic: MediaStream | null = null;
  screen: MediaStream | null = null;
  private peers: Peer[] = [];
  private closed = false;
  private retry = new Map<string, number>();
  constructor(
    private snapshot: Pick<Snapshot, 'self' | 'peers' | 'iceServers'>,
    private send: Send,
    private remote: (key: string, channel: Channel, stream: MediaStream | null) => void,
    private local: (mic: boolean, screen: MediaStream | null) => void,
    private error: (code: string) => void,
  ) {
    this.peers = snapshot.peers;
  }
  private publish() {
    this.local(!!this.mic, this.screen);
    this.send({ type: 'media', mic: !!this.mic, screen: !!this.screen });
  }
  async toggle(channel: Channel, quality: ScreenQuality) {
    const slot = channel === 'voice' ? 'mic' : 'screen';
    if (this[slot]) {
      this.stop(slot);
      return;
    }
    let stream: MediaStream;
    try {
      if (typeof RTCPeerConnection === 'undefined') throw new Error();
      stream =
        slot === 'mic'
          ? await navigator.mediaDevices.getUserMedia({
              audio: { echoCancellation: true, noiseSuppression: true },
            })
          : await captureScreen(quality);
    } catch {
      if (!this.closed) this.error('capture');
      return;
    }
    if (this.closed) {
      stream.getTracks().forEach((track) => track.stop());
      return;
    }
    this[slot] = stream;
    const primary = slot === 'mic' ? stream.getAudioTracks()[0] : stream.getVideoTracks()[0];
    if (primary)
      primary.onended = () => {
        if (this[slot] === stream) this.stop(slot);
      };
    this.publish();
    // The presence acknowledgement precedes offers at every receiver.
  }
  private stop(slot: 'mic' | 'screen') {
    this[slot]?.getTracks().forEach((track) => track.stop());
    this[slot] = null;
    this.publish();
    this.reconcile(this.peers);
  }
  private drop(id: string) {
    const call = this.calls.get(id);
    if (!call) return;
    this.calls.delete(id);
    call.pc.close();
    if (!call.outgoing) this.remote(id, call.channel, null);
  }
  private failed(id: string) {
    const call = this.calls.get(id);
    if (!call || this.closed) return;
    const key = `${call.peer}/${call.channel}`;
    if (call.outgoing && !this.retry.has(key)) {
      this.retry.set(
        key,
        window.setTimeout(() => {
          this.retry.delete(key);
          this.reconcile(this.peers);
        }, 4000),
      );
    }
    this.drop(id);
    this.error('rtc');
  }
  private relay(id: string, call: Call, data: Signal) {
    if (this.calls.has(id))
      this.send({ type: 'signal', to: call.peer, channel: call.channel, call: id, data });
  }
  private open(id: string, peer: string, channel: Channel, outgoing: boolean) {
    const pc = new RTCPeerConnection({ iceServers: this.snapshot.iceServers });
    const call: Call = {
      pc,
      peer,
      channel,
      outgoing,
      published: false,
      pending: [],
      chain: Promise.resolve(),
    };
    this.calls.set(id, call);
    pc.onicecandidate = (e) => {
      if (!e.candidate) return;
      const candidate = e.candidate.toJSON();
      if (call.published) this.relay(id, call, { type: 'ice', candidate });
      else if (call.pending.length < 64) call.pending.push(candidate);
    };
    pc.onconnectionstatechange = () => {
      if (pc.connectionState === 'failed') this.failed(id);
    };
    pc.ontrack = (e) => {
      if (!outgoing && this.calls.has(id) && e.streams[0]) this.remote(id, channel, e.streams[0]);
    };
    return call;
  }
  private async describe(id: string, call: Call, type: 'offer' | 'answer') {
    const desc = type === 'offer' ? await call.pc.createOffer() : await call.pc.createAnswer();
    await call.pc.setLocalDescription(desc);
    this.relay(id, call, { type, sdp: call.pc.localDescription!.sdp });
    call.published = true;
    for (const candidate of call.pending.splice(0)) this.relay(id, call, { type: 'ice', candidate });
  }
  reconcile(peers: Peer[]) {
    this.peers = peers;
    if (this.closed || typeof RTCPeerConnection === 'undefined') return;
    const self = peers.find((p) => p.id === this.snapshot.self);
    for (const [id, call] of this.calls) {
      const other = peers.find((p) => p.id === call.peer);
      const source = call.outgoing ? self : other;
      if (
        !other ||
        !(call.channel === 'voice' ? source?.mic : source?.screen) ||
        (call.outgoing && !(call.channel === 'voice' ? this.mic : this.screen))
      )
        this.drop(id);
    }
    for (const peer of peers.filter((p) => p.id !== this.snapshot.self)) {
      for (const channel of ['voice', 'screen'] as const) {
        const stream = channel === 'voice' ? self?.mic && this.mic : self?.screen && this.screen;
        if (
          !stream ||
          this.retry.has(`${peer.id}/${channel}`) ||
          [...this.calls.values()].some((c) => c.outgoing && c.peer === peer.id && c.channel === channel)
        )
          continue;
        const id = Array.from(crypto.getRandomValues(new Uint32Array(4)), (v) =>
          v.toString(16).padStart(8, '0'),
        ).join('');
        try {
          const call = this.open(id, peer.id, channel, true);
          stream
            .getTracks()
            .forEach((track) => call.pc.addTransceiver(track, { direction: 'sendonly', streams: [stream] }));
          call.chain = this.describe(id, call, 'offer').catch(() => this.failed(id));
        } catch {
          this.drop(id);
          this.error('rtc');
        }
      }
    }
  }
  receive({ from, channel, call: id, data }: Relay) {
    const peer = this.peers.find((p) => p.id === from);
    if (!peer || typeof RTCPeerConnection === 'undefined') return;
    let call = this.calls.get(id);
    if (data.type === 'offer') {
      if (call || (channel === 'voice' ? !peer.mic : !peer.screen || !peer.isHost)) return;
      for (const [oldId, old] of this.calls)
        if (!old.outgoing && old.peer === from && old.channel === channel) this.drop(oldId);
      try {
        call = this.open(id, from, channel, false);
      } catch {
        this.error('rtc');
        return;
      }
    }
    if (!call || call.peer !== from || call.channel !== channel || (data.type === 'answer' && !call.outgoing))
      return;
    const current = call;
    current.chain = current.chain
      .then(async () => {
        if (!this.calls.has(id)) return;
        if (data.type === 'ice') await current.pc.addIceCandidate(data.candidate);
        else {
          await current.pc.setRemoteDescription(data);
          if (data.type === 'offer') await this.describe(id, current, 'answer');
        }
      })
      .catch(() => this.failed(id));
  }
  dispose() {
    this.closed = true;
    for (const id of this.calls.keys()) this.drop(id);
    for (const timer of this.retry.values()) clearTimeout(timer);
    this.retry.clear();
    for (const stream of [this.mic, this.screen]) stream?.getTracks().forEach((track) => track.stop());
    this.mic = this.screen = null;
  }
}

type Remote = { channel: Channel; stream: MediaStream };
function useConnection(id: string, attempt: number) {
  const [snapshot, setSnapshot] = useState<Pick<Snapshot, 'name' | 'self' | 'host'> & { isHost: boolean }>();
  const [peers, setPeers] = useState<Peer[]>([]),
    [chat, setChat] = useState<Chat[]>([]);
  const [playback, setPlayback] = useState<Timeline>();
  const [status, setStatus] = useState<'connecting' | 'online' | 'retrying' | 'ended'>('connecting');
  const [error, setError] = useState(''),
    [mic, setMic] = useState(false),
    [screen, setScreen] = useState<MediaStream | null>(null);
  const [streams, setStreams] = useState<Record<string, Remote>>({});
  const socket = useRef<WebSocket | null>(null),
    media = useRef<RoomMedia | null>(null);
  const send: Send = (frame) => {
    const ws = socket.current;
    if (ws?.readyState !== WebSocket.OPEN || ws.bufferedAmount > 128 * 1024) {
      setError('request');
      return false;
    }
    ws.send(JSON.stringify(frame));
    return true;
  };
  useEffect(() => {
    let active = true,
      timer = 0,
      retries = 0,
      watchdog = 0;
    const abort = new AbortController();
    const resetMedia = () => {
      media.current?.dispose();
      media.current = null;
      setMic(false);
      setScreen(null);
      setStreams({});
    };
    const retry = () => {
      setStatus('retrying');
      timer = window.setTimeout(
        connect,
        Math.min(15_000, 600 * 2 ** Math.min(5, retries++)) + Math.random() * 300,
      );
    };
    const timeline = (value: Playback) => setPlayback({ ...value, received: performance.now() });
    const terminal = (code: string) => {
      setSnapshot(undefined);
      setChat([]);
      setPlayback(undefined);
      setError(code);
      setStatus('ended');
    };
    async function connect() {
      if (!active) return;
      try {
        await request(roomPath(id), { signal: abort.signal });
        if (!active) return;
        const url = new URL(`${roomPath(id)}/ws`, location.origin);
        url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
        const ws = new WebSocket(url);
        socket.current = ws;
        let seen = performance.now();
        const disconnect = (reason?: string) => {
          if (!active || socket.current !== ws) return;
          clearInterval(watchdog);
          socket.current = null;
          resetMedia();
          setPeers([]);
          if (reason) terminal(reason);
          else retry();
        };
        watchdog = window.setInterval(() => {
          if (performance.now() - seen > 65_000) {
            disconnect();
            ws.close();
          }
        }, 10_000);
        ws.onmessage = (e) => {
          if (!active || socket.current !== ws) return;
          seen = performance.now();
          const event: ServerEvent = JSON.parse(e.data);
          switch (event.type) {
            case 'heartbeat':
              send({ type: 'heartbeat' });
              break;
            case 'snapshot':
              setSnapshot({
                name: event.name,
                self: event.self,
                host: event.host,
                isHost: event.peers.some((peer) => peer.id === event.self && peer.isHost),
              });
              setPeers(event.peers);
              setChat(event.chat);
              timeline(event.playback);
              setStatus('online');
              setError('');
              retries = 0;
              media.current = new RoomMedia(
                event,
                send,
                (key, channel, stream) =>
                  setStreams((previous) => {
                    const next = { ...previous };
                    if (stream) next[key] = { channel, stream };
                    else delete next[key];
                    return next;
                  }),
                (micOn, share) => {
                  setMic(micOn);
                  setScreen(share);
                },
                setError,
              );
              break;
            case 'peers':
              setSnapshot((previous) => previous && { ...previous, host: event.host });
              setPeers(event.peers);
              media.current?.reconcile(event.peers);
              break;
            case 'chat':
              setChat((previous) => [...previous.slice(-63), event.message]);
              break;
            case 'playback':
              timeline(event.playback);
              break;
            case 'signal':
              media.current?.receive(event);
              break;
            case 'error':
              if (event.code !== 'peer_left') setError(event.code);
              break;
          }
        };
        ws.onclose = (e) => disconnect(e.code === 4000 ? e.reason || 'room_closed' : undefined);
      } catch (e) {
        if (!active) return;
        const code = codeOf(e);
        if (code === 'request') retry();
        else terminal(code);
      }
    }
    setError('');
    setStatus('connecting');
    void connect();
    return () => {
      active = false;
      clearTimeout(timer);
      clearInterval(watchdog);
      abort.abort();
      media.current?.dispose();
      media.current = null;
      socket.current?.close();
      socket.current = null;
    };
  }, [id, attempt]);
  return { snapshot, peers, chat, playback, status, error, setError, mic, screen, streams, send, media };
}

function StreamPlayer({
  stream,
  audio,
  muted = false,
}: {
  stream: MediaStream;
  audio?: boolean;
  muted?: boolean;
}) {
  const ref = useRef<HTMLMediaElement | null>(null),
    [blocked, setBlocked] = useState(false),
    t = useRoomText();
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let active = true;
    el.srcObject = stream;
    void el.play().catch(() => {
      if (active) setBlocked(true);
    });
    return () => {
      active = false;
      el.srcObject = null;
    };
  }, [stream]);
  const attach = (el: HTMLMediaElement | null) => {
    ref.current = el;
  };
  return (
    <>
      {audio ? (
        <audio ref={attach} autoPlay muted={muted} />
      ) : (
        <video
          ref={attach}
          playsInline
          autoPlay
          controls
          muted={muted}
          aria-label={t('共享屏幕', 'Shared screen')}
        />
      )}
      {blocked && (
        <button
          onClick={() =>
            void ref.current
              ?.play()
              .then(() => setBlocked(false))
              .catch(() => setBlocked(true))
          }
        >
          {t('点按以接收媒体', 'Tap to play shared media')}
        </button>
      )}
    </>
  );
}
function clock(value: number) {
  const s = Math.max(0, Math.floor(value || 0));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}
function SyncVideo({
  state,
  host,
  online,
  send,
}: {
  state: Timeline;
  host: boolean;
  online: boolean;
  send: Send;
}) {
  const t = useRoomText(),
    el = useRef<HTMLVideoElement>(null),
    stage = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(0),
    [duration, setDuration] = useState(0),
    [seek, setSeek] = useState<number>();
  const [blocked, setBlocked] = useState(false),
    [failed, setFailed] = useState(false),
    [attempt, setAttempt] = useState(0),
    [muted, setMuted] = useState(false);
  const latest = useRef({ state, online, host, send });
  latest.current = { state, online, host, send };
  const update = (position: number, playing: boolean) => {
    const { state: current, host: owner, online: connected, send: post } = latest.current;
    if (owner && connected)
      post({ type: 'playback', playback: { url: current.url, title: current.title, position, playing } });
  };
  function sync() {
    const video = el.current;
    const { state: current, online: connected } = latest.current;
    if (!video) return;
    if (!connected) {
      video.pause();
      return;
    }
    if (video.readyState < 1) return;
    const desired = current.position + (current.playing ? (performance.now() - current.received) / 1000 : 0);
    const target = Number.isFinite(video.duration) ? Math.min(video.duration, desired) : desired;
    if (Math.abs(video.currentTime - target) > (current.playing ? 1.15 : 0.15)) video.currentTime = target;
    if (current.playing && video.paused && !video.ended)
      void video
        .play()
        .then(() => setBlocked(false))
        .catch((e) => {
          if (e.name === 'NotAllowedError') setBlocked(true);
        });
    if (!current.playing) {
      video.pause();
      setBlocked(false);
    }
  }
  useEffect(() => {
    const video = el.current;
    if (!video) return;
    let active = true,
      destroy: (() => void) | undefined;
    setFailed(false);
    setBlocked(false);
    setDuration(0);
    setNow(0);
    setSeek(undefined);
    const abort = new AbortController();
    async function attach(video: HTMLVideoElement) {
      let src = mediaUrl(state.url);
      // Each viewer needs their own session-bound relay URL for a catalog item.
      if (src.origin === location.origin && src.pathname === '/play') {
        const params = new URLSearchParams({
          source: src.searchParams.get('source') || '',
          id: src.searchParams.get('id') || '',
        });
        const film = await request<{ episodes: string[]; playback_urls?: string[] }>(
          `/api/detail?${params}`,
          { signal: abort.signal },
        );
        const index = Math.max(0, (Number(src.searchParams.get('episode')) || 1) - 1);
        src = mediaUrl(film.playback_urls?.[index] || film.episodes?.[index] || '');
      }
      if (!active) return;
      if (/\.m3u8(?:$|[?#/])/i.test(src.href) && !video.canPlayType('application/vnd.apple.mpegurl')) {
        const { default: Hls } = await import('hls.js');
        if (!active) return;
        if (!Hls.isSupported()) {
          setFailed(true);
          return;
        }
        const player = new Hls({ capLevelToPlayerSize: true, backBufferLength: 30 });
        destroy = () => player.destroy();
        player.on(Hls.Events.ERROR, (_, event) => {
          if (event.fatal && active) setFailed(true);
        });
        player.loadSource(src.href);
        player.attachMedia(video);
      } else video.src = src.href;
    }
    void attach(video).catch(() => {
      if (active) setFailed(true);
    });
    return () => {
      active = false;
      abort.abort();
      destroy?.();
      video.removeAttribute('src');
      video.load();
    };
  }, [state.url, attempt]);
  useEffect(sync, [state, online]);
  useEffect(() => {
    if (!host || !online || !state.playing) return;
    const timer = window.setInterval(() => {
      const v = el.current;
      if (v && !v.seeking && !v.paused) update(v.currentTime, true);
    }, 4000);
    return () => clearInterval(timer);
  }, [host, online, state.playing]);
  const commitSeek = (value: number) => {
    setSeek(undefined);
    if (el.current) el.current.currentTime = value;
    update(value, state.playing);
  };
  return (
    <div ref={stage} className="wr-player">
      <video
        ref={el}
        playsInline
        muted={muted}
        preload="metadata"
        disablePictureInPicture
        aria-label={state.title || t('同步视频', 'Synced video')}
        onLoadedMetadata={sync}
        onCanPlay={sync}
        onDurationChange={() => setDuration(Number.isFinite(el.current?.duration) ? el.current!.duration : 0)}
        onTimeUpdate={() => setNow(el.current?.currentTime || 0)}
        onError={() => {
          if (el.current?.currentSrc) setFailed(true);
        }}
        onEnded={() => update(el.current?.currentTime || 0, false)}
      />
      <div className="wr-controls">
        {host && (
          <button
            disabled={!online || failed}
            onClick={() => {
              const v = el.current;
              if (!v) return;
              if (state.playing) {
                v.pause();
                update(v.currentTime, false);
              } else {
                if (v.ended) v.currentTime = 0;
                void v
                  .play()
                  .then(() => update(v.currentTime, true))
                  .catch(() => setFailed(true));
              }
            }}
          >
            {state.playing ? t('暂停', 'Pause') : t('播放', 'Play')}
          </button>
        )}
        <span>
          {clock(now)}
          {duration > 0 && ` / ${clock(duration)}`}
        </span>
        {host && duration > 0 && (
          <input
            type="range"
            aria-label={t('调整进度', 'Seek')}
            min="0"
            max={duration}
            step="0.1"
            value={seek ?? Math.min(now, duration)}
            disabled={!online}
            onChange={(e) => setSeek(+e.target.value)}
            onPointerUp={(e) => commitSeek(+e.currentTarget.value)}
            onKeyUp={(e) => commitSeek(+e.currentTarget.value)}
            onBlur={() => {
              if (seek !== undefined) commitSeek(seek);
            }}
          />
        )}
        <button aria-pressed={muted} onClick={() => setMuted(!muted)}>
          {muted ? t('取消静音', 'Unmute') : t('静音', 'Mute')}
        </button>
        {document.fullscreenEnabled && (
          <button
            aria-label={t('全屏', 'Full screen')}
            onClick={() =>
              void (
                document.fullscreenElement ? document.exitFullscreen() : stage.current?.requestFullscreen()
              )?.catch(() => {})
            }
          >
            <Maximize size={16} />
          </button>
        )}
      </div>
      {blocked && <button onClick={sync}>{t('点按以跟随播放', 'Tap to follow playback')}</button>}
      {failed && (
        <p role="alert">
          {t('此视频无法播放。', 'This video could not be played.')}{' '}
          <button onClick={() => setAttempt((a) => a + 1)}>{t('重试', 'Retry')}</button>
        </p>
      )}
    </div>
  );
}

function SourceForm({
  send,
  initial,
  initialTitle,
  disabled,
}: {
  send: Send;
  initial: string;
  initialTitle: string;
  disabled: boolean;
}) {
  const t = useRoomText(),
    [url, setUrl] = useState(initial),
    [title, setTitle] = useState(initialTitle),
    [error, setError] = useState('');
  function apply(e: FormEvent) {
    e.preventDefault();
    setError('');
    try {
      if (!/^(https?:\/\/|\/play\?)/i.test(url.trim())) throw new Error('invalid_playback');
      const media = mediaUrl(url.trim());
      if (
        media.origin === location.origin &&
        media.pathname === '/play' &&
        !(media.searchParams.get('source') && media.searchParams.get('id'))
      )
        throw new Error('invalid_playback');
      send({
        type: 'playback',
        playback: { url: media.href, title: title.trim(), position: 0, playing: false },
      });
    } catch {
      setError('invalid_playback');
    }
  }
  return (
    <form className="wr-form" onSubmit={apply}>
      <label>
        {t('视频地址', 'Video URL')}
        <input
          required
          maxLength={4096}
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder={t('媒体地址或本站播放页链接', 'Media URL or player link from this site')}
        />
      </label>
      <label>
        {t('影片标题（可选）', 'Video title (optional)')}
        <input maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <button className="primary" disabled={disabled}>
        {t('载入视频', 'Load video')}
      </button>
      {error && <p role="alert">{explain(error, t)}</p>}
    </form>
  );
}

function ChatPanel({
  messages,
  send,
  online,
  composer,
}: {
  messages: Chat[];
  send: Send;
  online: boolean;
  composer: RefObject<HTMLInputElement | null>;
}) {
  const t = useRoomText(),
    lang = useLang(),
    [draft, setDraft] = useState('');
  const log = useRef<HTMLOListElement>(null),
    follow = useRef(true);
  useEffect(() => {
    if (log.current && follow.current) log.current.scrollTop = log.current.scrollHeight;
  }, [messages]);
  return (
    <section className="wr-card wr-conversation">
      <h2>
        <MessageCircle size={19} />
        {t('聊天', 'Chat')}
      </h2>
      {messages.length === 0 && <p className="wr-empty">{t('还没有消息。', 'No messages yet.')}</p>}
      <ol
        ref={log}
        role="log"
        aria-label={t('房间消息', 'Room messages')}
        className="wr-chat"
        onScroll={(e) => {
          const n = e.currentTarget;
          follow.current = n.scrollHeight - n.clientHeight - n.scrollTop < 40;
        }}
      >
        {messages.map((m) => (
          <li key={m.id}>
            <div>
              <strong>{m.name}</strong>
              <time dateTime={new Date(m.time).toISOString()}>
                {new Date(m.time).toLocaleTimeString(lang, { hour: '2-digit', minute: '2-digit' })}
              </time>
            </div>
            <span>{m.text}</span>
          </li>
        ))}
      </ol>
      <form
        className="wr-compose"
        onSubmit={(e) => {
          e.preventDefault();
          if (draft.trim() && send({ type: 'chat', text: draft.trim() })) {
            follow.current = true;
            setDraft('');
          }
        }}
      >
        <input
          id="room-chat-message"
          ref={composer}
          aria-label={t('聊天消息', 'Chat message')}
          maxLength={1000}
          placeholder={t('写一条消息…', 'Write a message…')}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <button className="secondary" disabled={!online || !draft.trim()}>
          {t('发送', 'Send')}
        </button>
      </form>
    </section>
  );
}
function AdmissionForm({ id, joined }: { id: string; joined: () => void }) {
  const t = useRoomText(),
    [secret, setSecret] = useState(''),
    [error, setError] = useState(''),
    [busy, setBusy] = useState(false);
  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError('');
    try {
      await request(`${roomPath(id)}/admit`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ password: secret }),
      });
      joined();
    } catch (e) {
      setError(codeOf(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form className="wr-card wr-form wr-admission" onSubmit={submit}>
      <h2>{t('加入受保护的房间', 'Join protected room')}</h2>
      <label>
        {t('入室密码', 'Room password')}
        <input
          type="password"
          required
          maxLength={128}
          autoComplete="off"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
        />
      </label>
      {error && (
        <p className="wr-alert" role="alert">
          {explain(error, t)}
        </p>
      )}
      <button className="primary" disabled={busy || !secret}>
        {t('进入房间', 'Enter room')}
      </button>
    </form>
  );
}
function WatchRoom({
  id,
  leave,
  initial,
  initialTitle,
}: {
  id: string;
  leave: () => void;
  initial: string;
  initialTitle: string;
}) {
  const t = useRoomText(),
    [attempt, setAttempt] = useState(0),
    room = useConnection(id, attempt);
  const [copy, setCopy] = useState<'ok' | 'manual'>(),
    [busy, setBusy] = useState(false),
    [confirmClose, setConfirmClose] = useState(false),
    [speakers, setSpeakers] = useState(true);
  const composer = useRef<HTMLInputElement>(null);
  const [quality, setQuality] = useState<ScreenQuality>('smooth');
  const actual = room.screen?.getVideoTracks()[0]?.getSettings();
  const snap = room.snapshot,
    online = room.status === 'online',
    host = snap?.isHost ?? false;
  const sharing = room.peers.find((p) => p.screen),
    shared = room.screen || Object.values(room.streams).find((s) => s.channel === 'screen')?.stream;
  const captureAvailable = typeof RTCPeerConnection !== 'undefined' && !!navigator.mediaDevices;
  const invite = new URL('/watch-room', location.origin);
  invite.searchParams.set('room', id);
  async function toggle(channel: Channel) {
    setBusy(true);
    room.setError('');
    try {
      await room.media.current?.toggle(channel, quality);
    } finally {
      setBusy(false);
    }
  }
  async function closeRoom() {
    setBusy(true);
    try {
      await request(roomPath(id), { method: 'DELETE' });
      leave();
    } catch (e) {
      room.setError(codeOf(e));
    } finally {
      setBusy(false);
    }
  }
  const statusLabel = online
    ? t('已连接', 'Connected')
    : room.status === 'retrying'
      ? t('正在重新连接…', 'Reconnecting…')
      : room.status === 'ended'
        ? t('已断开', 'Disconnected')
        : t('正在连接…', 'Connecting…');
  return (
    <>
      <header className="wr-head">
        <div>
          <button className="wr-leave" onClick={leave}>
            <ArrowLeft size={16} aria-hidden="true" />
            {t('离开房间', 'Leave room')}
          </button>
          <h1>{snap?.name || t('观影室', 'Watch room')}</h1>
          <p className="wr-status" data-online={online} role="status">
            {room.error === 'admission_required' ? t('需要入室密码', 'Room password required') : statusLabel}
            {online && ` · ${t('房主', 'Host')} ${snap?.host}`}
          </p>
        </div>
        <div className="wr-row">
          {snap && (
            <button
              className="secondary wr-chat-jump"
              aria-controls="room-chat-message"
              onClick={() => {
                composer.current?.focus({ preventScroll: true });
                composer.current?.scrollIntoView({ block: 'center', behavior: 'instant' });
              }}
            >
              <MessageCircle size={16} />
              {t('跳到聊天', 'Jump to chat')}
            </button>
          )}
          <button
            className="secondary"
            disabled={!online}
            onClick={async () => {
              try {
                await navigator.clipboard.writeText(invite.href);
                setCopy('ok');
              } catch {
                setCopy('manual');
              }
            }}
          >
            {copy === 'ok' ? <Check size={16} /> : <Copy size={16} />}
            {copy === 'ok' ? t('已复制', 'Copied') : t('复制邀请链接', 'Copy invite link')}
          </button>
        </div>
      </header>
      {copy === 'ok' && (
        <span className="wr-sr" role="status">
          {t('邀请链接已复制。', 'Invite link copied.')}
        </span>
      )}
      {copy === 'manual' && (
        <label>
          {t('请手动复制邀请链接', 'Copy this invite link manually')}
          <input readOnly value={invite.href} onFocus={(e) => e.target.select()} />
        </label>
      )}
      {room.error && room.error !== 'admission_required' && (
        <p className="wr-alert" role="alert">
          {explain(room.error, t)}
        </p>
      )}
      {room.error === 'admission_required' && (
        <AdmissionForm id={id} joined={() => setAttempt((n) => n + 1)} />
      )}
      {room.status === 'ended' && room.error !== 'admission_required' && (
        <button className="secondary" onClick={() => setAttempt((n) => n + 1)}>
          {t('重新加入', 'Rejoin')}
        </button>
      )}
      {snap && (
        <div className="wr-grid">
          <section className="wr-card wr-theater">
            <h2>
              {sharing
                ? t('共享屏幕', 'Shared screen')
                : room.playback?.title || t('同步放映', 'Synced playback')}
            </h2>
            {sharing ? (
              shared ? (
                <StreamPlayer stream={shared} muted={!!room.screen || !speakers} />
              ) : (
                <p role="status">{t('正在连接共享画面…', 'Connecting to the shared screen…')}</p>
              )
            ) : room.playback?.url ? (
              <SyncVideo state={room.playback} host={host} online={online} send={room.send} />
            ) : (
              <div className="wr-stage">
                <Clapperboard size={32} strokeWidth={1.4} />
                <p>
                  {host
                    ? t(
                        '载入视频或共享屏幕，开始一起看。',
                        'Load a video or share your screen to start watching.',
                      )
                    : t('正在等待房主开始放映。', 'Waiting for the host to start playback.')}
                </p>
              </div>
            )}
            {host && (
              <details open={!!initial && !room.playback?.url && !sharing}>
                <summary>{t('设置视频来源', 'Video source')}</summary>
                <SourceForm
                  initial={initial}
                  initialTitle={initialTitle}
                  disabled={!online || !!sharing}
                  send={room.send}
                />
              </details>
            )}
            {!host && room.playback?.url && <p>{t('播放进度由房主控制。', 'The host controls playback.')}</p>}
          </section>
          <ChatPanel composer={composer} messages={room.chat} send={room.send} online={online} />
          <section className="wr-card wr-people">
            <h2>
              <Users size={19} />
              {t('房间成员', 'Participants')} <small>{room.peers.length} / 12</small>
            </h2>
            <ul className="wr-members">
              {room.peers.map((p) => (
                <li key={p.id}>
                  <strong>{p.name}</strong>
                  {p.id === snap.self && <small>{t('你', 'You')}</small>}
                  {p.isHost && <small>{t('房主', 'Host')}</small>}
                  {p.mic && <Mic size={15} aria-label={t('麦克风已开', 'Microphone on')} />}{' '}
                  {p.screen && <Monitor size={15} aria-label={t('正在共享', 'Sharing screen')} />}
                </li>
              ))}
            </ul>
            <div className="wr-row">
              <button
                className="secondary"
                disabled={!online || busy || !captureAvailable}
                aria-pressed={room.mic}
                onClick={() => void toggle('voice')}
              >
                {room.mic ? <Mic size={16} /> : <MicOff size={16} />}{' '}
                {room.mic ? t('关闭麦克风', 'Turn mic off') : t('打开麦克风', 'Turn mic on')}
              </button>
              <button aria-pressed={!speakers} onClick={() => setSpeakers(!speakers)}>
                <Headphones size={16} />
                {speakers ? t('静音通话', 'Mute call') : t('恢复通话声音', 'Unmute call')}
              </button>
            </div>
            {host && captureAvailable && navigator.mediaDevices?.getDisplayMedia !== undefined && (
              <div className="wr-share">
                <label className="wr-quality">
                  {t('屏幕共享画质', 'Screen share quality')}
                  <select
                    value={quality}
                    disabled={busy || !!room.screen}
                    onChange={(e) => setQuality(e.target.value as ScreenQuality)}
                  >
                    <option value="smooth">{t('流畅', 'Smooth')} · 720p / 15 fps</option>
                    <option value="hd">{t('高清', 'HD')} · 1080p / 30 fps</option>
                    <option value="ultra">{t('超清', 'Ultra HD')} · 1440p / 30 fps</option>
                  </select>
                </label>
                <button
                  className="secondary"
                  disabled={!online || busy}
                  aria-pressed={!!room.screen}
                  onClick={() => void toggle('screen')}
                >
                  <Monitor size={16} />
                  {room.screen ? t('停止共享', 'Stop sharing') : t('共享屏幕', 'Share screen')}
                </button>
                {room.screen && (
                  <small role="status">
                    {actual?.width && actual?.height
                      ? `${t('实际采集', 'Capturing')} · ${actual.width} × ${actual.height}${actual.frameRate ? ` / ${Math.round(actual.frameRate)} fps` : ''}`
                      : t(
                          '画质由浏览器和所选屏幕决定。',
                          'Quality depends on the browser and the selected surface.',
                        )}
                  </small>
                )}
              </div>
            )}
            {host && captureAvailable && !navigator.mediaDevices?.getDisplayMedia && (
              <p>{t('此浏览器不支持共享屏幕。', 'This browser does not support screen sharing.')}</p>
            )}
            {!captureAvailable && (
              <p>
                {t(
                  '语音和屏幕共享需要支持 WebRTC 的浏览器及 HTTPS 或 localhost。',
                  'Voice and screen sharing require a WebRTC browser and HTTPS or localhost.',
                )}
              </p>
            )}
            {Object.entries(room.streams)
              .filter(([, s]) => s.channel === 'voice')
              .map(([key, s]) => (
                <StreamPlayer key={key} stream={s.stream} audio muted={!speakers} />
              ))}

            {host && online && (
              <div className="wr-row wr-end">
                {confirmClose ? (
                  <>
                    <p>{t('结束观影并断开所有成员？', 'End this room for everyone?')}</p>
                    <button disabled={busy} onClick={closeRoom}>
                      {t('确认结束', 'Confirm close')}
                    </button>
                    <button onClick={() => setConfirmClose(false)}>{t('取消', 'Cancel')}</button>
                  </>
                ) : (
                  <button onClick={() => setConfirmClose(true)}>{t('结束房间', 'Close room')}</button>
                )}
              </div>
            )}
          </section>
        </div>
      )}
    </>
  );
}

function Lobby({ settings, enter }: { settings: Settings; enter: (id: string) => void }) {
  const t = useRoomText(),
    [name, setName] = useState(''),
    [mode, setMode] = useState<'create' | 'join'>('create'),
    [listed, setListed] = useState(false),
    [secret, setSecret] = useState(''),
    [invite, setInvite] = useState(''),
    [error, setError] = useState(''),
    [busy, setBusy] = useState(false);
  const [external, setExternal] = useState<{ healthy: boolean; stats: boolean }>();
  type Listed = { id: string; name: string; host: string; members: number; locked: boolean };
  const [directory, setDirectory] = useState<Listed[]>();
  const [loadingList, setLoadingList] = useState(true);
  const [revision, refresh] = useState(0);
  const [owned, setOwned] = useState<{ id: string; name: string; members: number }[]>([]);
  useEffect(() => {
    const abort = new AbortController();
    setLoadingList(true);
    Promise.all([
      request<typeof owned>(`${base}/rooms`, { signal: abort.signal }),
      request<Listed[]>(`${base}/rooms/public`, { signal: abort.signal }),
    ])
      .then(([mine, listed]) => {
        setOwned(mine);
        setDirectory(listed);
      })
      .catch((e) => {
        if (!abort.signal.aborted) setError(codeOf(e));
      })
      .finally(() => {
        if (!abort.signal.aborted) setLoadingList(false);
      });
    return () => abort.abort();
  }, [revision]);
  async function create(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError('');
    try {
      const data = await request<{ id: string }>(`${base}/rooms`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name, isPublic: listed, password: secret }),
      });
      enter(data.id);
    } catch (e) {
      setError(codeOf(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <header className="wr-head">
        <h1>{t('一起看', 'Watch together')}</h1>
      </header>
      <div className="wr-lobby">
        <section className="wr-card wr-entry">
          <fieldset className="wr-modes">
            <legend className="wr-sr">{t('入室方式', 'Room actions')}</legend>
            {(['create', 'join'] as const).map((action) => (
              <label key={action}>
                <input
                  type="radio"
                  name="room-action"
                  value={action}
                  checked={mode === action}
                  onChange={() => {
                    setMode(action);
                    setError('');
                  }}
                />
                <span>
                  {action === 'create' ? <Plus size={16} /> : <KeyRound size={16} />}
                  {action === 'create' ? t('创建房间', 'Create a room') : t('接受邀请', 'Join a room')}
                </span>
              </label>
            ))}
          </fieldset>
          {mode === 'create' ? (
            <form className="wr-form" onSubmit={create}>
              <label>
                {t('房间名称', 'Room name')}
                <input
                  value={name}
                  required
                  maxLength={80}
                  placeholder={t('周末放映', 'Weekend screening')}
                  onChange={(e) => setName(e.target.value)}
                />
              </label>
              <label>
                {t('入室密码（可选）', 'Room password (optional)')}
                <input
                  type="password"
                  value={secret}
                  maxLength={128}
                  autoComplete="off"
                  onChange={(e) => setSecret(e.target.value)}
                />
              </label>
              <label className="wr-check">
                <input type="checkbox" checked={listed} onChange={(e) => setListed(e.target.checked)} />
                {t('列入本站公开房间', 'List in this site’s public rooms')}
              </label>
              <small>
                {listed
                  ? t(
                      '已登录的用户可以在大厅找到此房间。',
                      'Signed-in users can find this room in the lobby.',
                    )
                  : t(
                      '仅持有邀请链接或邀请码的人可以找到此房间。',
                      'Only people with the invite link or code can find this room.',
                    )}
              </small>
              <button className="primary" disabled={busy || !name.trim()}>
                {t('创建房间', 'Create room')}
              </button>
            </form>
          ) : (
            <form
              className="wr-form"
              onSubmit={(e) => {
                e.preventDefault();
                const code = inviteCode(invite);
                if (code) enter(code);
                else setError('invalid_invite');
              }}
            >
              <label>
                {t('邀请链接或邀请码', 'Invite link or room code')}
                <input
                  value={invite}
                  onChange={(e) => setInvite(e.target.value)}
                  autoCapitalize="none"
                  spellCheck={false}
                  required
                  maxLength={4096}
                />
              </label>
              <button className="secondary" disabled={!invite.trim()}>
                {t('进入房间', 'Join room')}
              </button>
            </form>
          )}
          {error && (
            <p className="wr-alert" role="alert">
              {explain(error, t)}
            </p>
          )}
        </section>
        <div className="wr-stack">
          <section className="wr-card">
            <div className="wr-head">
              <h2>
                <Users size={19} aria-hidden="true" />
                {t('公开房间', 'Public rooms')}
              </h2>
              <button
                className="secondary"
                disabled={loadingList}
                onClick={() => {
                  setError('');
                  refresh((n) => n + 1);
                }}
              >
                <RefreshCw size={15} aria-hidden="true" />
                {t('刷新列表', 'Refresh list')}
              </button>
            </div>
            {!directory ? (
              loadingList && <ListSkeleton count={3} label={t('正在载入房间…', 'Loading rooms…')} />
            ) : directory.length ? (
              <ul className="wr-directory">
                {directory.map((room) => (
                  <li key={room.id}>
                    <button className="secondary" onClick={() => enter(room.id)}>
                      <span className="wr-room-description">
                        <strong>{room.name}</strong>
                        <small>
                          {t('房主', 'Host')} {room.host} ·{' '}
                          {t(`${room.members} 人在线`, `${room.members} online`)}
                          {room.locked && ` · ${t('需要密码', 'Password required')}`}
                        </small>
                      </span>
                      <ArrowRight size={17} aria-hidden="true" />
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <Empty figure="rooms" title={t('暂无公开房间', 'No public rooms yet')} />
            )}
          </section>
          {!!owned.length && (
            <section className="wr-card">
              <h2>{t('我创建的房间', 'Rooms you host')}</h2>
              <div className="wr-row">
                {owned.map((room) => (
                  <button key={room.id} className="secondary" onClick={() => enter(room.id)}>
                    {room.name} · {t(`${room.members} 人在线`, `${room.members} online`)}
                  </button>
                ))}
              </div>
            </section>
          )}
        </div>
      </div>
      {(settings.externalPageUrl || (settings.admin && settings.externalConfigured)) && (
        <section className="wr-card">
          <h2>{t('外部观影服务', 'External watch service')}</h2>
          <div className="wr-row">
            {settings.externalPageUrl && (
              <a className="secondary" href={settings.externalPageUrl} target="_blank" rel="noreferrer">
                {t('打开外部观影室', 'Open external watch rooms')} ↗
              </a>
            )}
            {settings.admin && settings.externalConfigured && (
              <button
                className="secondary"
                disabled={busy}
                onClick={async () => {
                  setBusy(true);
                  setError('');
                  try {
                    setExternal(await request(`${base}/external-status`));
                  } catch (e) {
                    setError(codeOf(e));
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                {t('检查外部服务', 'Check external service')}
              </button>
            )}
          </div>
          {external && (
            <p role="status">
              {t('健康检查', 'Health')} · {external.healthy ? t('正常', 'OK') : t('失败', 'Failed')}　
              {t('统计接口', 'Statistics')} · {external.stats ? t('正常', 'OK') : t('失败', 'Failed')}
            </p>
          )}
        </section>
      )}
    </>
  );
}
export default function Rooms() {
  const t = useRoomText(),
    [params, setParams] = useSearchParams(),
    [settings, setSettings] = useState<Settings>(),
    [error, setError] = useState(''),
    [attempt, retry] = useState(0);
  const id = params.get('room'),
    initial = params.get('media') || '',
    title = params.get('title') || '';
  useEffect(() => {
    const abort = new AbortController();
    setError('');
    request<Settings>(`${base}/config`, { signal: abort.signal })
      .then(setSettings)
      .catch((e) => {
        if (!abort.signal.aborted) setError(codeOf(e));
      });
    return () => abort.abort();
  }, [attempt]);
  function enter(id: string) {
    const next = new URLSearchParams({ room: id });
    if (initial) next.set('media', initial);
    if (title) next.set('title', title);
    setParams(next);
  }
  return (
    <div className="wr">
      <style>{styles}</style>
      {error ? (
        <>
          <p role="alert">{explain(error, t)}</p>
          <button onClick={() => retry((n) => n + 1)}>{t('重试', 'Retry')}</button>
        </>
      ) : !settings ? (
        <p role="status">{t('正在载入观影室…', 'Loading watch rooms…')}</p>
      ) : !settings.enabled ? (
        <>
          <h1>{t('一起看', 'Watch together')}</h1>
          <p>{explain('rooms_disabled', t)}</p>
          {settings.admin && (
            <a className="secondary" href="/admin">
              {t('站点管理', 'Site administration')}
            </a>
          )}
        </>
      ) : id ? (
        <WatchRoom key={id} id={id} leave={() => setParams({})} initial={initial} initialTitle={title} />
      ) : (
        <Lobby settings={settings} enter={enter} />
      )}
    </div>
  );
}
const styles = `
.wr { container: watch / inline-size; display: grid; gap: clamp(1rem, 2vw, 1.6rem); color: var(--text); min-width: 0; }
.wr :is(h1,h2,strong) { overflow-wrap: anywhere; }
.wr h1 { font-size: clamp(1.85rem, 4.2cqw, 3rem); line-height: 1.12; }
.wr h2 { display: flex; align-items: center; gap: .55rem; font-size: 1.12rem; }
.wr h2 svg { color: var(--accent); }
.wr h2 small { margin-inline-start: auto; white-space: nowrap; }
.wr small, .wr time { font-size: .82rem; font-weight: 450; color: var(--muted); }
.wr time { white-space: nowrap; }
.wr p { line-height: 1.55; }
.wr-head, .wr-row, .wr-controls, .wr-share { display: flex; align-items: center; flex-wrap: wrap; gap: .5rem; }
.wr-head { justify-content: space-between; column-gap: 1rem; }
.wr-head > div { min-width: 0; }
.wr-head .wr-status { margin-block-start: .5rem; overflow-wrap: anywhere; }
.wr-status::before { content: ''; display: inline-block; width: .5rem; height: .5rem; border-radius: 50%; border: 1px solid var(--muted); margin-inline-end: .5rem; vertical-align: .08em; }
.wr-status[data-online=true]::before { background: var(--accent); border-color: var(--accent); }
.wr :is(button, .secondary, select) { min-height: 44px; }
.wr button { display: inline-flex; align-items: center; justify-content: center; gap: .45rem; padding-inline: .8rem; border-radius: var(--radius-sm, .55rem); }
.wr .wr-leave { padding-inline: 0; color: var(--muted); min-width: 44px; }
.wr :is(button[aria-pressed=true], .wr-modes input:checked + span) { color: var(--accent); background: var(--soft); }
.wr .wr-sr, .wr-modes input { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; border: 0; }
.wr-grid, .wr-lobby, .wr-stack, .wr-card, .wr-form { display: grid; gap: 1rem; align-content: start; min-width: 0; }
.wr-lobby, .wr-grid { align-items: start; }
.wr-card { padding: clamp(1rem, 2.2cqw, 1.5rem); background: var(--panel); border: 1px solid var(--line); border-radius: var(--radius-lg, 1rem); }
.wr-form button { justify-self: start; }
.wr input, .wr select { min-width: 0; color: var(--text); background: var(--bg); border: 1px solid var(--line); }
.wr .wr-modes { display: grid; grid-template-columns: 1fr 1fr; gap: .25rem; border: 1px solid var(--line); background: var(--soft); border-radius: var(--radius-sm, .65rem); padding: .2rem; margin: 0 0 .3rem; min-width: 0; }
.wr-modes label { min-width: 0; position: relative; cursor: pointer; }
.wr-modes span { display: flex; align-items: center; justify-content: center; gap: .4rem; text-align: center; min-height: 44px; padding: .4rem; color: var(--muted); border: 1px solid transparent; border-radius: var(--radius-sm, .5rem); }
.wr .wr-modes input:checked + span { color: var(--accent); background: var(--panel); border-color: var(--line); }
.wr-modes input:focus-visible + span { outline: 3px solid var(--focus); outline-offset: 1px; }
.wr .wr-check { display: flex; align-items: center; gap: .65rem; min-height: 44px; cursor: pointer; }
.wr .wr-check input { width: 1.15rem; height: 1.15rem; accent-color: var(--accent); }
.wr-form .wr-check + small { margin-top: -.75rem; }
.wr-empty { background: var(--soft); color: var(--muted); padding: 1rem; border-radius: var(--radius-sm, .6rem); max-width: none; }
.wr-directory, .wr-members, .wr-chat { list-style: none; padding: 0; margin: 0; }
.wr-directory li + li { border-top: 1px solid var(--line); }
.wr-directory .secondary { justify-content: space-between; text-align: start; padding: .8rem .5rem; border: 0; width: 100%; }
.wr-room-description { display: grid; gap: .22rem; min-width: 0; overflow-wrap: anywhere; }
.wr-directory svg { color: var(--accent); }
.wr video, .wr-stage { width: 100%; aspect-ratio: 16/9; border-radius: var(--radius-sm, .65rem); }
.wr video { object-fit: contain; background: var(--soft); }
.wr-stage { display: grid; place-content: center; justify-items: center; gap: .75rem; padding: 1rem; text-align: center; color: var(--accent); background: var(--soft); background-image: radial-gradient(ellipse at 50% 80%, color-mix(in srgb, var(--accent) 12%, transparent), transparent 80%); }
.wr-stage p { max-width: 32ch; }
.wr summary { font-weight: 600; color: var(--accent); cursor: pointer; min-height: 44px; padding: .65rem 0; }
.wr details[open] summary { margin-bottom: .3rem; }
.wr-controls { gap: .25rem; font-size: .88rem; padding-block-start: .4rem; }
.wr-controls input { flex: 1 1 5rem; width: 5rem; accent-color: var(--accent); }
.wr-player:fullscreen { display: grid; align-content: center; padding: 1rem; background: var(--bg); }
.wr-player:fullscreen video { max-height: 85vh; }
.wr-members { display: flex; flex-wrap: wrap; gap: .4rem; }
.wr-members li { display: flex; align-items: center; gap: .4rem; min-width: 0; background: var(--soft); border-radius: var(--radius-sm, .55rem); padding: .35rem .65rem; }
.wr-share { align-items: end; padding-block-start: 1rem; border-top: 1px solid var(--line); }
.wr-share small { flex-basis: 100%; }
.wr-quality { max-width: 100%; }
.wr-admission { width: min(100%, 24rem); }
.wr-chat { max-height: min(46dvh, 24rem); overflow-y: auto; overscroll-behavior: contain; scrollbar-gutter: stable; }
.wr-chat:empty { display: none; }
.wr-chat li { padding: .65rem 0; overflow-wrap: anywhere; }
.wr-chat li + li { border-top: 1px solid var(--line); }
.wr-chat li div { display: flex; align-items: baseline; justify-content: space-between; gap: .5rem; }
.wr-chat li span { white-space: pre-wrap; }
.wr-compose { display: flex; align-items: center; gap: .5rem; }
.wr-compose input { flex: 1; width: 0; scroll-margin-block: 5rem; }
.wr-end { border-top: 1px solid var(--line); padding-block-start: .5rem; }
.wr-end button { color: var(--issue); }
.wr-end button:last-child:not(:only-child) { color: var(--text); }
.wr .wr-alert { color: var(--issue); }
@media (hover: hover) { .wr button:not(.primary):not(:disabled):hover, .wr-modes label:hover span { background: var(--soft); } }
@container watch (min-width: 44rem) { .wr-lobby { grid-template-columns: minmax(17rem, .95fr) minmax(0, 1.15fr); } }
@container watch (min-width: 52rem) {
  .wr .wr-chat-jump { display: none; }
  .wr-grid { grid-template-columns: minmax(0, 1.8fr) minmax(16.5rem, 1fr); grid-template-areas: 'theater chat' 'people chat'; }
  .wr-theater { grid-area: theater; } .wr-conversation { grid-area: chat; align-self: start; } .wr-people { grid-area: people; }
}
@container watch (max-width: 24rem) { .wr-entry .wr-form > button { width: 100%; } .wr-controls { row-gap: 0; } }
`;
