import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { api, ApiError, client, message, query } from "./api";
import { usePlugins, type Plugin } from "./plugins";
import PluginPage from "./PluginPage";
import { useText } from "./preferences";
import { Empty, Problem, Waiting } from "./ui";
import "./magnet-player.css";

type VideoFile = {
  index: number;
  name: string;
  size: number;
  mime: string;
  streamUrl: string;
};
type Job = {
  id: string;
  status: "resolving" | "ready" | "error";
  name: string;
  peers?: number | null;
  downloadedBytes?: number;
  totalBytes?: number;
  files: VideoFile[];
  error: string | null;
};
const jobsPath = "/api/magnet/jobs";
const trackerLimit = 12;
const jobPath = (id: string) => `${jobsPath}/${encodeURIComponent(id)}`;

function validMagnet(value: string) {
  try {
    const url = new URL(value);
    return (
      url.protocol === "magnet:" &&
      url.searchParams
        .getAll("xt")
        .some((xt) => /^urn:btih:(?:[a-f0-9]{40}|[a-z2-7]{32})$/i.test(xt))
    );
  } catch {
    return false;
  }
}

function trackerListUrl(input: string) {
  try {
    const url = new URL(input);
    if (
      url.protocol === "https:" &&
      !url.username &&
      !url.password &&
      !url.hash
    )
      return url.href;
  } catch {
    // An empty field opts out of extra trackers.
  }
}

async function readTrackers(url: string, signal: AbortSignal) {
  const response = await fetch(url, {
    signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]),
    credentials: "omit",
    referrerPolicy: "no-referrer",
    redirect: "error",
  });
  if (!response.ok || !response.body)
    throw new Error("Tracker list unavailable");
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = "",
    bytes = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return text + decoder.decode();
    bytes += value.byteLength;
    if (bytes > 32 * 1024) {
      await reader.cancel();
      throw new Error("Tracker list too large");
    }
    text += decoder.decode(value, { stream: true });
  }
}

function attachTrackers(magnet: string, list: string) {
  const url = new URL(magnet);
  const entries = [
    ...url.searchParams.getAll("tr"),
    ...list.split(/\r?\n/).map((line) => line.trim()),
  ];
  url.searchParams.delete("tr");
  const seen = new Set<string>();
  for (const entry of entries) {
    if (seen.size === trackerLimit) break;
    if (!entry.toLowerCase().startsWith("udp://")) continue;
    try {
      const tracker = new URL(entry);
      if (
        !tracker.hostname ||
        !Number(tracker.port) ||
        tracker.username ||
        tracker.password ||
        tracker.hash
      )
        continue;
      const key = `${tracker.hostname.toLowerCase()}:${tracker.port}`;
      if (seen.has(key)) continue;
      seen.add(key);
      url.searchParams.append("tr", tracker.href);
      if (new TextEncoder().encode(url.href).length > 8192) return magnet;
    } catch {
      // Ignore unsupported list entries.
    }
  }
  return seen.size ? url.href : magnet;
}

function streamSource(job: Job, file: VideoFile, user: string) {
  try {
    const url = new URL(file.streamUrl, window.location.origin);
    if (
      url.origin !== window.location.origin ||
      url.pathname !== `${jobPath(job.id)}/files/${file.index}/stream`
    )
      return;
    url.searchParams.set("expectedUser", user);
    return url.pathname + url.search;
  } catch {
    return;
  }
}

function sizeLabel(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  const power = Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024)));
  return `${(bytes / 1024 ** power).toFixed(1)} ${["B", "KiB", "MiB", "GiB", "TiB"][power]}`;
}

// A cancelled creation may already have reached the server. Keep its promise so
// Stop and route cleanup can delete the same job as soon as its ID is known.
function startJob(
  user: string,
  magnet: string,
  trackerList: string | undefined,
  listFailed: () => void,
) {
  const preparation = new AbortController();
  let submitted = false;
  async function create() {
    let link = magnet;
    if (trackerList) {
      try {
        link = attachTrackers(
          magnet,
          await readTrackers(trackerList, preparation.signal),
        );
      } catch {
        preparation.signal.throwIfAborted();
        listFailed();
      }
    }
    preparation.signal.throwIfAborted();
    submitted = true;
    return api<Job>(query(jobsPath, { expectedUser: user }), {
      method: "POST",
      body: JSON.stringify({ magnet: link }),
    });
  }
  const created = create();
  let deleting: Promise<void> | undefined;
  function close() {
    preparation.abort();
    if (!submitted) return Promise.resolve();
    deleting ??= created
      .then(
        async (job) => {
          const response = await fetch(
            query(jobPath(job.id), { expectedUser: user }),
            {
              method: "DELETE",
              keepalive: true,
              credentials: "same-origin",
            },
          );
          if (!response.ok && ![403, 404].includes(response.status))
            throw new ApiError("", response.status);
        },
        () => {},
      )
      .catch((error) => {
        deleting = undefined;
        throw error;
      });
    return deleting;
  }
  return {
    created,
    close,
    get closing() {
      return preparation.signal.aborted;
    },
  };
}

function NativeVideo({ file, source }: { file: VideoFile; source: string }) {
  const t = useText(),
    ref = useRef<HTMLVideoElement>(null);
  const [phase, setPhase] = useState<
    "loading" | "ready" | "playing" | "waiting" | "ended" | "error"
  >("loading");
  const [ahead, setAhead] = useState(0);
  useEffect(() => {
    const video = ref.current!;
    video.src = source;
    return () => {
      video.pause();
      video.removeAttribute("src");
      video.load(); // Release an outstanding Range request on stop or file change.
    };
  }, [source]);
  function updateBuffer(video: HTMLVideoElement) {
    const { currentTime, buffered } = video;
    let seconds = 0;
    for (let i = 0; i < buffered.length; i++) {
      if (buffered.start(i) <= currentTime && currentTime <= buffered.end(i)) {
        seconds = buffered.end(i) - currentTime;
        break;
      }
    }
    setAhead(Math.floor(seconds));
  }
  return (
    <section className="magnet-video">
      <h2>{file.name}</h2>
      <video
        ref={ref}
        controls
        playsInline
        preload="metadata"
        width="960"
        height="540"
        aria-label={file.name}
        onProgress={(e) => updateBuffer(e.currentTarget)}
        onTimeUpdate={(e) => updateBuffer(e.currentTarget)}
        onSeeking={() => setPhase("waiting")}
        onWaiting={() => setPhase("waiting")}
        onCanPlay={(e) =>
          setPhase(e.currentTarget.paused ? "ready" : "playing")
        }
        onSeeked={(e) => {
          updateBuffer(e.currentTarget);
          setPhase(e.currentTarget.paused ? "ready" : "playing");
        }}
        onPause={(e) => {
          if (!e.currentTarget.error && !e.currentTarget.ended)
            setPhase("ready");
        }}
        onPlaying={() => setPhase("playing")}
        onEnded={() => setPhase("ended")}
        onError={() => setPhase("error")}
      />
      {phase === "error" ? (
        <Problem>
          {t(
            "无法播放此文件。请检查节点连接，或选择浏览器支持的视频格式。",
            "This file could not play. Check the peer connection or choose a video format your browser supports.",
          )}
        </Problem>
      ) : (
        <div className="magnet-media-status">
          <span role="status">
            {phase === "loading"
              ? t("正在读取视频…", "Loading video…")
              : phase === "waiting"
                ? t("正在缓冲…", "Buffering…")
                : phase === "playing"
                  ? t("正在播放", "Playing")
                  : phase === "ended"
                    ? t("播放结束", "Playback ended")
                    : t("可以播放", "Ready to play")}
          </span>
          <span>{t(`已缓冲 ${ahead} 秒`, `${ahead} s buffered ahead`)}</span>
        </div>
      )}
    </section>
  );
}

function useJob(user: string, initial?: Job) {
  const status = useQuery({
    queryKey: ["magnet-player", user, initial?.id],
    enabled: !!initial,
    initialData: initial,
    queryFn: ({ signal }) =>
      api<Job>(query(jobPath(initial!.id), { expectedUser: user }), {
        signal,
        cache: "no-store",
      }),
    staleTime: 0,
    gcTime: 0,
    retry: false,
    refetchInterval: (q) =>
      (q.state.error instanceof ApiError && q.state.error.status < 500) ||
      q.state.data?.status === "error"
        ? false
        : 1800,
    refetchOnWindowFocus: true,
  });
  useEffect(() => {
    if (
      status.error instanceof ApiError &&
      [403, 409].includes(status.error.status)
    ) {
      void client.invalidateQueries({ queryKey: ["/api/plugins", user] });
    }
  }, [status.error, user]);
  const denied =
    status.error instanceof ApiError &&
    [401, 403, 404, 409].includes(status.error.status);
  return { status, denied, job: initial ? status.data ?? initial : undefined };
}

function JobPlayback({ job, index, user }: { job: Job; index?: number; user: string }) {
  const t = useText();
  const file = job.files.find(item => item.index === index);
  const source = file && streamSource(job, file, user);
  return (
    <>
      {file &&
        (source ? (
          <NativeVideo key={source} file={file} source={source} />
        ) : (
          <Problem>{t("视频地址无效。", "Invalid stream address.")}</Problem>
        ))}
      {job.totalBytes != null &&
        job.totalBytes > 0 &&
        job.downloadedBytes != null && (
          <div className="magnet-transfer">
            <label htmlFor="magnet-transfer">
              {t("已接收", "Downloaded")} · {sizeLabel(job.downloadedBytes)} /{" "}
              {sizeLabel(job.totalBytes)}
            </label>
            <progress
              id="magnet-transfer"
              value={job.downloadedBytes}
              max={job.totalBytes}
            />
          </div>
        )}
    </>
  );
}

function Workspace({
  user,
  initialMagnet,
  plugin,
}: {
  user: string;
  initialMagnet: string;
  plugin: Plugin;
}) {
  const t = useText();
  const [draft, setDraft] = useState<{ magnet: string; trackerList?: string }>({ magnet: initialMagnet });
  const [index, setIndex] = useState<number>();
  const [trackerWarning, setTrackerWarning] = useState(false);
  const current = useRef<ReturnType<typeof startJob> | null>(null);
  const [initial, setJob] = useState<Job>(),
    [busy, setBusy] = useState(false),
    [stopping, setStopping] = useState(false);
  const [stopped, setStopped] = useState(false),
    [error, setError] = useState<unknown>();
  const { job, status, denied } = useJob(user, initial);
  useEffect(() => {
    function release() {
      const session = current.current;
      current.current = null;
      void session?.close().catch(() => {});
    }
    function hide() {
      release();
      setJob(undefined);
      setBusy(false);
      setStopping(false);
    }
    window.addEventListener("pagehide", hide);
    return () => {
      window.removeEventListener("pagehide", hide);
      release();
    };
  }, []);
  async function submit(magnet: string, trackerList: string) {
    if (current.current) return;
    if (!validMagnet(magnet.trim())) return "invalidMagnet";
    const address = trackerListUrl(trackerList.trim());
    if (trackerList.length > 2048 || (trackerList.trim() && !address)) return "invalidTracker";
    setDraft({ magnet, trackerList });
    setIndex(undefined);
    setTrackerWarning(false);
    const session = startJob(user, magnet.trim(), address, () =>
      setTrackerWarning(true),
    );
    current.current = session;
    setBusy(true);
    setStopped(false);
    setError(undefined);
    try {
      const created = await session.created;
      if (current.current === session && !session.closing) setJob(created);
    } catch (cause) {
      if (current.current !== session || session.closing) return;
      current.current = null;
      setBusy(false);
      setError(cause);
      if (cause instanceof ApiError && [403, 409].includes(cause.status))
        void client.invalidateQueries({ queryKey: ["/api/plugins", user] });
    }
  }
  async function stop() {
    const session = current.current;
    if (!session || stopping) return;
    setStopping(true);
    setJob(undefined);
    setError(undefined);
    try {
      await session.close();
      if (current.current !== session) return;
      current.current = null;
      setBusy(false);
      setStopped(true);
    } catch (cause) {
      if (current.current === session) {
        setError(cause);
        if (cause instanceof ApiError && [401, 409].includes(cause.status))
          void client.invalidateQueries({ queryKey: ["/api/session"] });
      }
    } finally {
      if (!current.current || current.current === session) setStopping(false);
    }
  }
  async function invoke(method: string, params: unknown) {
    if (method === "magnet.stop") return stop();
    if (method === "magnet.refresh" && job) {
      await status.refetch();
      return;
    }
    if (!params || typeof params !== "object") throw new Error("Invalid magnet request");
    const data = params as Record<string, unknown>;
    if (method === "magnet.start" && typeof data.magnet === "string" && typeof data.trackerList === "string") {
      return submit(data.magnet, data.trackerList);
    }
    if (method === "magnet.select" && !denied && job?.status === "ready" && job.id === data.id) {
      const file = job.files.find(item => item.index === data.index);
      if (file || data.index === null) {
        setIndex(file?.index);
        return;
      }
    }
    throw new Error("Unknown magnet action or file");
  }
  return (
    <div className="magnet-workspace">
      <PluginPage plugin={plugin} user={user} title={t("磁力播放器", "Magnet player")} onCall={invoke}
        state={{ draft, busy, stopping, stopped, trackerWarning, index, denied,
          error: error != null ? message(error) : undefined,
          problem: status.isError ? message(status.error) : undefined,
          job: job && {
            id: job.id, status: job.status, name: denied ? "" : job.name,
            peers: denied ? undefined : job.peers, error: denied ? undefined : job.error,
            files: denied ? [] : job.files.map(file => ({ index: file.index, name: file.name, size: sizeLabel(file.size) })),
          },
        }} />
      {job && !denied && !stopping && <JobPlayback user={user} job={job} index={index} />}
    </div>
  );
}

export default function MagnetPlayer() {
  const t = useText(),
    { user, permissions, list } = usePlugins();
  const location = useLocation(),
    navigate = useNavigate();
  const [prefill, setPrefill] = useState("");
  const plugin = list.data?.plugins.find(entry => entry.id === "magnet-player");
  useEffect(() => {
    if (typeof location.state?.magnet !== "string") return;
    setPrefill(location.state.magnet);
    void navigate(location.pathname, {
      replace: true,
      state: null,
      preventScrollReset: true,
    });
  }, [location, navigate]);
  return (
    <section className="magnet-page">
      <header className="page-intro">
        <h1>{t("磁力播放器", "Magnet player")}</h1>
      </header>
      {!permissions ? (
        list.isError ? (
          <Problem retry={list.refetch}>{message(list.error)}</Problem>
        ) : (
          <Waiting />
        )
      ) : !permissions.enabled.has("magnet-player") || !plugin?.page ? (
        <Empty figure="playback"
          title={t("磁力播放器未启用", "Magnet player is off")}
          hint={t(
            "在插件页启用后即可从磁力链接播放视频。",
            "Enable Magnet player in Plugins to stream a video from a magnet link.",
          )}
          action={
            <Link className="text-action" to="/plugins">
              {t("打开插件页", "Open plugins")}
            </Link>
          }
        />
      ) : (
        <Workspace
          key={JSON.stringify([user, prefill])}
          plugin={plugin}
          user={user}
          initialMagnet={prefill}
        />
      )}
    </section>
  );
}
