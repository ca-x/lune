import { useEffect, useState } from "react";
import { api, ApiError, client, query } from "../api";
import { useText } from "../preferences";
import "./child-playback.css";

const ROOT = "/api/parental-control";
const HEARTBEAT = 3_000;
const LEASE = 8_000;
const REQUEST_TIMEOUT = 1_350;
const STALL_TIMEOUT = 1_250;

type Notice = "exhausted" | "schedule" | "occupied" | "connection" | "account" | "forbidden";
type Snapshot = { remaining: number | null; notice?: Notice };
type Time = { remainingSeconds: number; blockedBySchedule?: boolean };
type Permission = Time & { permitted: boolean; blockedInMillis?: number };
type Signal = { playerId: string; sequence: number; playing: boolean };
type Request = { signal: Signal; controller: AbortController; started: number; playback: number };

const initial: Snapshot = { remaining: null };

function seconds(value: Time) {
  const remaining = value?.remainingSeconds;
  if (!Number.isFinite(remaining) || remaining < 0) throw new Error("Invalid playback time");
  return remaining;
}

function failure(error: unknown): Notice {
  if (error instanceof ApiError) {
    if (error.status === 409) return "account";
    if (error.status === 401 || error.status === 403) return "forbidden";
  }
  return "connection";
}

async function fetchWithTimeout<T>(url: string, signal: AbortSignal, options: RequestInit = {}) {
  const attempt = new AbortController();
  const cancel = () => attempt.abort();
  if (signal.aborted) cancel();
  else signal.addEventListener("abort", cancel, { once: true });
  const timer = window.setTimeout(cancel, REQUEST_TIMEOUT);
  try {
    return await api<T>(url, {
      ...options, signal: attempt.signal, cache: "no-store", credentials: "same-origin",
    });
  } finally {
    clearTimeout(timer);
    signal.removeEventListener("abort", cancel);
  }
}

function connect(video: HTMLVideoElement, username: string, update: (snapshot: Snapshot) => void) {
  const playerId = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  const playbackUrl = query(`${ROOT}/playback`, { expectedUser: username });
  const timeUrl = query(`${ROOT}/time`, { expectedUser: username });
  let sequence = 0;
  let playback = 0;
  let phase: "idle" | "starting" | "watching" = "idle";
  let disposed = false;
  let current: Request | undefined;
  let timeCheck: AbortController | undefined;
  let pulse = false;
  let release = false;
  let needsRelease = false;
  let timer: number | undefined;
  let heartbeat: number | undefined;
  let leaseEnd = 0;
  let quotaEnd = 0;
  let blackoutStart = Infinity;
  let position = video.currentTime;
  let lastAdvance = 0;
  let resumeOnAdvance = false;
  let snapshot = initial;

  function publish(remaining: number | null, notice?: Notice) {
    if (disposed || (remaining === snapshot.remaining && notice === snapshot.notice)) return;
    snapshot = { remaining, notice };
    update(snapshot);
  }

  function stop(notice = snapshot.notice) {
    if (phase !== "idle") ++playback;
    phase = "idle";
    resumeOnAdvance = false;
    pulse = false;
    release ||= needsRelease;
    clearTimeout(timer);
    clearTimeout(heartbeat);
    publish(snapshot.remaining, notice);
    // Cancel the in-flight heartbeat before sending the higher-sequence release.
    if (current?.signal.playing) {
      const interrupted = current;
      current = undefined;
      interrupted.controller.abort();
    }
    pump();
  }

  function block(notice: Notice) {
    video.pause();
    stop(notice);
  }

  function buffer() {
    stop();
    position = video.currentTime;
    resumeOnAdvance = !video.paused && !video.ended;
  }

  function advanced(now: number) {
    const time = video.currentTime;
    const moved = time > position && !video.paused && !video.ended && !video.seeking;
    position = time;
    if (moved) lastAdvance = now;
    return moved;
  }

  function tick() {
    clearTimeout(timer);
    if (phase !== "watching") return;
    const now = performance.now();
    advanced(now);
    const stallAt = lastAdvance + STALL_TIMEOUT;
    const left = Math.max(0, Math.ceil((quotaEnd - now) / 1000));
    if (now >= blackoutStart) {
      publish(left, "schedule");
      block("schedule");
    } else if (!left) {
      publish(0, "exhausted");
      block("exhausted");
    } else if (now >= leaseEnd) {
      block("connection");
    } else if (now >= stallAt) {
      // Native media can stop advancing without a waiting event or a lower readyState.
      buffer();
    } else {
      publish(left);
      timer = window.setTimeout(tick, Math.min(stallAt, leaseEnd, blackoutStart, quotaEnd - (left - 1) * 1000) - now);
    }
  }

  function scheduleHeartbeat() {
    heartbeat = window.setTimeout(() => {
      pulse = true;
      pump();
    }, Math.max(0, leaseEnd - LEASE + HEARTBEAT - performance.now()));
  }

  async function send(request: Request) {
    const { signal, controller, started } = request;
    const options = {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(signal),
      keepalive: !signal.playing,
    };
    try {
      let result: Permission;
      try {
        result = await fetchWithTimeout<Permission>(playbackUrl, controller.signal, options);
      } catch (error) {
        const canRetry = !(error instanceof ApiError) || error.status >= 500;
        if (!canRetry || controller.signal.aborted || (signal.playing && request.playback !== playback)) throw error;
        result = await fetchWithTimeout<Permission>(playbackUrl, controller.signal, options);
      }
      if (disposed || current !== request || request.playback !== playback) return;
      const remaining = seconds(result);
      if (typeof result.permitted !== "boolean") throw new Error("Invalid playback permission");
      if (!remaining) void client.invalidateQueries({ queryKey: [`${ROOT}/time`, username] });
      const restriction = result.blockedBySchedule ? "schedule" : remaining === 0 ? "exhausted" : undefined;
      if (!signal.playing) {
        const notice = snapshot.notice === "exhausted" ? undefined : snapshot.notice;
        publish(remaining, restriction ?? notice);
      } else if (!result.permitted || remaining === 0) {
        const notice = restriction ?? "occupied";
        publish(remaining, notice);
        block(notice);
      } else if (video.paused || video.ended) {
        stop();
      } else {
        phase = "watching";
        leaseEnd = started + LEASE;
        quotaEnd = started + remaining * 1000;
        blackoutStart = typeof result.blockedInMillis === "number" && Number.isFinite(result.blockedInMillis)
          ? started + Math.max(0, result.blockedInMillis) : Infinity;
        tick();
        if (phase === "watching") scheduleHeartbeat();
      }
    } catch (error) {
      if (!disposed && current === request && request.playback === playback) {
        const notice = failure(error);
        if (signal.playing) block(notice);
        else if (!snapshot.notice || notice === "account" || notice === "forbidden") {
          publish(snapshot.remaining, notice);
        }
      }
    } finally {
      if (current === request) {
        current = undefined;
        pump();
      }
    }
  }

  function pump() {
    if (current || (!release && (!pulse || disposed))) return;
    const playing = !release;
    if (playing) pulse = false;
    else release = false;
    needsRelease = playing;
    current = {
      signal: { playerId, sequence: ++sequence, playing },
      controller: new AbortController(),
      started: performance.now(),
      playback,
    };
    void send(current);
  }

  function playing() {
    if (video.paused || video.ended) return;
    if (document.hidden) {
      leave();
      return;
    }
    if (!navigator.onLine) {
      block("connection");
      return;
    }
    if (snapshot.notice === "schedule" || snapshot.remaining === 0) {
      block(snapshot.notice === "schedule" ? "schedule" : "exhausted");
      refresh();
      return;
    }
    if (phase === "watching") {
      tick();
      return;
    }
    if (phase === "starting") return;
    position = video.currentTime;
    lastAdvance = performance.now();
    resumeOnAdvance = false;
    phase = "starting";
    timer = window.setTimeout(() => block("connection"), HEARTBEAT);
    pulse = true;
    pump();
  }

  function stalled() {
    if (video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA) buffer();
  }

  function timeupdate() {
    if (advanced(performance.now()) && resumeOnAdvance) playing();
  }

  function leave() {
    video.pause();
    stop();
  }

  function refresh() {
    if (disposed || phase !== "idle" || document.hidden) return;
    timeCheck?.abort();
    const check = new AbortController();
    const requestedAt = sequence;
    timeCheck = check;
    const stillCurrent = () => !disposed && !check.signal.aborted && phase === "idle" && sequence === requestedAt;
    void fetchWithTimeout<Time>(timeUrl, check.signal).then((result) => {
      if (!stillCurrent()) return;
      const remaining = seconds(result);
      if (!remaining) void client.invalidateQueries({ queryKey: [`${ROOT}/time`, username] });
      publish(remaining, result.blockedBySchedule ? "schedule" : remaining === 0 ? "exhausted" : snapshot.notice === "occupied" ? "occupied" : undefined);
    }).catch((error: unknown) => {
      if (stillCurrent()) publish(snapshot.remaining, failure(error));
    });
  }

  const visibility = () => document.hidden ? leave() : refresh();
  const offline = () => block("connection");
  const stopped = () => stop();
  const error = () => { stop(); refresh(); };
  const events = { playing, pause: stopped, waiting: buffer, stalled, timeupdate, ended: stopped, emptied: stopped, error };
  for (const [name, listener] of Object.entries(events)) video.addEventListener(name, listener);
  document.addEventListener("visibilitychange", visibility);
  window.addEventListener("pagehide", leave);
  window.addEventListener("pageshow", refresh);
  window.addEventListener("offline", offline);
  window.addEventListener("online", refresh);
  refresh();
  return () => {
    disposed = true;
    timeCheck?.abort();
    for (const [name, listener] of Object.entries(events)) video.removeEventListener(name, listener);
    document.removeEventListener("visibilitychange", visibility);
    window.removeEventListener("pagehide", leave);
    window.removeEventListener("pageshow", refresh);
    window.removeEventListener("offline", offline);
    window.removeEventListener("online", refresh);
    leave();
  };
}

export function useChildPlayback(video: HTMLVideoElement | null, username?: string) {
  const [snapshot, update] = useState(initial);
  useEffect(() => {
    if (!video || !username) return;
    update(initial);
    return connect(video, username, update);
  }, [video, username]);
  return snapshot;
}

function clock(seconds: number) {
  const whole = Math.ceil(seconds);
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

export function ChildPlaybackStatus({ remaining, notice }: Snapshot) {
  const t = useText();
  const messages: Record<Notice, string> = {
    exhausted: t("观看时间已用完。", "Your viewing time is up."),
    schedule: t("现在是休息时间，暂时不能播放。", "It’s break time. You can watch again later."),
    occupied: t("这个账号正在其他页面播放。先暂停那边，再点播放。", "This account is playing on another page. Pause it there, then press Play here."),
    connection: t("暂时无法确认观看时间。请检查网络后再点播放。", "Viewing time could not be checked. Check your connection, then press Play again."),
    account: t("登录账号已切换。请重新打开播放页面。", "The signed-in account changed. Reopen this playback page."),
    forbidden: t("当前账号没有播放权限。请让家长检查设置。", "This account can’t play the video. Ask a parent to check the settings."),
  };
  return (
    <div className="child-playback-time">
      <span role="timer" aria-live="off" className="child-playback-clock">
        {remaining !== null ? t(`剩余 ${clock(remaining)}`, `Time left ${clock(remaining)}`)
          : notice ? t("观看时间暂不可用", "Viewing time unavailable")
          : t("正在读取观看时间…", "Checking viewing time…")}
      </span>
      <div role="status" className="child-playback-message">{notice && messages[notice]}</div>
    </div>
  );
}
