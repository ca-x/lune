import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Film, Magnet, Play, Square, Users } from "lucide-react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { api, ApiError, client, message, query } from "./api";
import { usePlugins } from "./plugins";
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
const defaultTrackerList = "https://cf.trackerslist.com/best.txt";
const trackerLimit = 12;
const jobPath = (id: string) => `${jobsPath}/${encodeURIComponent(id)}`;
const jobErrors: Record<string, string> = {
  "Could not open torrent metadata": "无法读取种子元数据。",
  "Timed out waiting for torrent metadata":
    "等待种子元数据超时，请检查是否有可用节点。",
  "Torrent contains no supported video files": "种子内没有支持的视频文件。",
  "Torrent metadata exceeds playback limits": "种子元数据超出播放限制。",
  "Torrent exceeds the 4 GiB job limit": "种子超过单个任务 4 GiB 的上限。",
  "Magnet cache is full": "磁力播放缓存已满。",
  "Torrent transfer failed": "种子传输失败。",
  Stopped: "会话已停止。",
};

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

function JobDetails({
  initial,
  user,
  stop,
}: {
  initial: Job;
  user: string;
  stop: () => void;
}) {
  const t = useText(),
    [index, setIndex] = useState<number>();
  const status = useQuery({
    queryKey: ["magnet-player", user, initial.id],
    initialData: initial,
    queryFn: ({ signal }) =>
      api<Job>(query(jobPath(initial.id), { expectedUser: user }), {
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
  const job = status.data ?? initial,
    file = job.files.find((f) => f.index === index);
  const source = file && streamSource(job, file, user);
  return (
    <>
      {status.isError && (
        <Problem retry={status.refetch}>{message(status.error)}</Problem>
      )}
      <div className="magnet-metadata">
        {!denied && (
          <>
            <div>
              <h2>{job.name || t("种子元数据", "Torrent metadata")}</h2>
              <p role="status">
                {job.status === "resolving"
                  ? t(
                      "正在从节点获取文件列表…",
                      "Retrieving the file list from peers…",
                    )
                  : job.status === "error"
                    ? t("解析失败", "Could not resolve torrent")
                    : t(
                        `元数据已就绪 · ${job.files.length} 个视频文件`,
                        `Metadata ready · ${job.files.length} video ${job.files.length === 1 ? "file" : "files"}`,
                      )}
              </p>
            </div>
            <span className="magnet-peers">
              <Users size={16} aria-hidden />
              {t("已连接节点", "Connected peers")}
              <strong>{job.peers ?? t("未知", "Unknown")}</strong>
            </span>
          </>
        )}
        <button type="button" className="secondary" onClick={stop}>
          <Square size={15} aria-hidden />
          {job.status === "resolving"
            ? t("取消任务", "Cancel session")
            : t("停止会话", "Stop session")}
        </button>
      </div>
      {!denied && job.status === "error" && (
        <Problem>
          {job.error && jobErrors[job.error]
            ? t(jobErrors[job.error], job.error)
            : t(
                "未能获取种子信息，请检查链接或稍后重试。",
                "Could not retrieve torrent metadata. Check the magnet link or try again later.",
              )}
        </Problem>
      )}
      {!denied &&
        job.status === "ready" &&
        (job.files.length ? (
          <div className="magnet-files">
            <label htmlFor="magnet-file">
              <Film size={17} aria-hidden />
              {t("选择视频文件", "Choose a video file")}
            </label>
            <select
              id="magnet-file"
              value={index ?? ""}
              onChange={(e) =>
                setIndex(
                  e.target.value === "" ? undefined : Number(e.target.value),
                )
              }
            >
              <option value="">{t("请选择文件…", "Select a file…")}</option>
              {job.files.map((f) => (
                <option key={f.index} value={f.index}>
                  {f.name} · {sizeLabel(f.size)}
                </option>
              ))}
            </select>
          </div>
        ) : (
          <p>
            {t(
              "种子内没有可播放的视频文件。",
              "This torrent contains no playable video files.",
            )}
          </p>
        ))}
      {!denied &&
        file &&
        (source ? (
          <NativeVideo key={source} file={file} source={source} />
        ) : (
          <Problem>{t("视频地址无效。", "Invalid stream address.")}</Problem>
        ))}
      {!denied &&
        job.totalBytes != null &&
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
}: {
  user: string;
  initialMagnet: string;
}) {
  const t = useText(),
    [magnet, setMagnet] = useState(initialMagnet),
    [trackerList, setTrackerList] = useState(defaultTrackerList),
    [trackerWarning, setTrackerWarning] = useState(false);
  const current = useRef<ReturnType<typeof startJob> | null>(null);
  const [job, setJob] = useState<Job>(),
    [busy, setBusy] = useState(false),
    [stopping, setStopping] = useState(false);
  const [stopped, setStopped] = useState(false),
    [error, setError] = useState<unknown>();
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
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (current.current) return;
    const input = event.currentTarget.elements.namedItem(
      "magnet",
    ) as HTMLTextAreaElement;
    if (!validMagnet(magnet.trim())) {
      input.setCustomValidity(
        t(
          "请粘贴含 BitTorrent v1 标识（btih）的磁力链接。",
          "Paste a magnet link with a BitTorrent v1 identifier (btih).",
        ),
      );
      input.reportValidity();
      return;
    }
    const address = trackerListUrl(trackerList.trim());
    if (trackerList.trim() && !address) {
      setError(
        Error(
          t(
            "请填写 HTTPS Tracker 列表地址，或留空。",
            "Enter an HTTPS tracker list URL or leave it blank.",
          ),
        ),
      );
      return;
    }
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
  return (
    <div className="magnet-workspace">
      <form className="magnet-form" onSubmit={submit} method="post">
        <label htmlFor="magnet-link">
          <Magnet size={18} aria-hidden />
          {t("磁力链接", "Magnet link")}
        </label>
        <textarea
          id="magnet-link"
          name="magnet"
          required
          value={magnet}
          rows={3}
          placeholder="magnet:?xt=urn:btih:…"
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          readOnly={busy}
          onChange={(e) => {
            e.target.setCustomValidity("");
            setMagnet(e.target.value);
            setStopped(false);
            setError(undefined);
          }}
        />
        <label htmlFor="magnet-tracker-list">
          {t("附加 Tracker 列表", "Additional tracker list")}
        </label>
        <input
          id="magnet-tracker-list"
          type="url"
          maxLength={2048}
          value={trackerList}
          readOnly={busy}
          autoComplete="off"
          spellCheck={false}
          aria-describedby="magnet-tracker-note"
          onChange={(e) => {
            setTrackerList(e.target.value);
            setError(undefined);
            setTrackerWarning(false);
          }}
        />
        <p id="magnet-tracker-note">
          {t(
            "仅添加 UDP Tracker。留空时只使用磁力链接自带的 Tracker。",
            "Only UDP trackers are added. Leave this blank to use the trackers in the magnet link.",
          )}
        </p>
        {trackerWarning && (
          <p role="status">
            {t(
              "Tracker 列表未能读取，正在使用磁力链接自带的 Tracker。",
              "Could not read the tracker list. Using the trackers in the magnet link.",
            )}
          </p>
        )}
        {(!job || stopping) && (
          <div className="magnet-actions">
            {busy ? (
              <button
                key="stop"
                type="button"
                className="secondary"
                onClick={(e) => {
                  e.preventDefault();
                  void stop();
                }}
                disabled={stopping}
              >
                <Square size={15} aria-hidden />
                {stopping
                  ? t("正在停止…", "Stopping…")
                  : error
                    ? t("重试停止会话", "Retry stopping session")
                    : t("取消任务", "Cancel session")}
              </button>
            ) : (
              <button key="start" type="submit" className="primary">
                <Play size={16} aria-hidden />
                {t("获取文件列表", "Load files")}
              </button>
            )}
            <span role="status">
              {stopped
                ? t("会话已停止。", "Session stopped.")
                : busy && !job && !stopping && !error
                  ? t("正在创建会话…", "Starting session…")
                  : ""}
            </span>
          </div>
        )}
      </form>
      {error != null && <Problem>{message(error)}</Problem>}
      {job && !stopping && <JobDetails user={user} initial={job} stop={stop} />}
    </div>
  );
}

export default function MagnetPlayer() {
  const t = useText(),
    { user, permissions, list } = usePlugins();
  const location = useLocation(),
    navigate = useNavigate();
  const [prefill, setPrefill] = useState("");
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
      ) : !permissions.enabled.has("magnet-player") ? (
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
          user={user}
          initialMagnet={prefill}
        />
      )}
    </section>
  );
}
