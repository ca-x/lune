import { needsConservativeMedia, signedRelayUrl } from "../smartSources";
import { mediaUrl, parsePlaylist, type Playlist } from "./playlist";
import { transfer, type VerifiedRelay } from "./transfer";
import { Zip, type Disk } from "./zip";

export type Plan = {
  ext: string;
  url: string;
  playlist?: Playlist;
  size?: number;
  verified?: VerifiedRelay;
};
export type ExportFormat = "original" | "zip" | "ts" | "mp4";
export function availableFormats(plan: Plan): ExportFormat[] {
  if (!plan.playlist) return ["original"];
  return plan.playlist.transportStream ? ["zip", "ts", "mp4"] : ["zip"];
}
export type Progress = {
  bytes: number;
  part: number;
  parts: number;
  retry: boolean;
};

type MirrorScope = { Playlist?: string; Segment?: { playlist: string; sha256: string } };
function mirrorScope(url: string): MirrorScope | undefined {
  if (!signedRelayUrl(url)) return;
  const match = /^\/api\/media\/relay\/([\w-]+)\.[\w-]+\/stream\.[a-z0-9]+$/i.exec(new URL(url).pathname);
  if (!match) return;
  try {
    // The grant advertises scope. The relay authenticates it and verifies the bytes on GET.
    const bytes = Uint8Array.from(atob(match[1].replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
    return JSON.parse(new TextDecoder().decode(bytes))?.mirror;
  } catch {
    return undefined;
  }
}

export async function prepare(
  input: string,
  signal: AbortSignal,
  route?: "verified-mirrors",
): Promise<Plan> {
  let url = mediaUrl(input, location.href);
  const verified = route === "verified-mirrors" ? { saveData: needsConservativeMedia } : undefined;
  const root = verified ? mirrorScope(url)?.Playlist : undefined;
  if (verified && !root) throw new Error("format");
  for (let depth = 0; depth < 4; depth++) {
    if (root && mirrorScope(url)?.Playlist !== root) throw new Error("format");
    let text = "",
      bytes = 0,
      finalUrl = url;
    let file: Plan | undefined;
    let decoder = new TextDecoder();
    await transfer(
      url,
      signal,
      {
        reset: async () => {
          text = "";
          bytes = 0;
          decoder = new TextDecoder();
        },
        write: async (chunk) => {
          bytes += chunk.length;
          if (bytes > 4 * 1024 * 1024) throw new Error("large");
          text += decoder.decode(chunk, { stream: true });
        },
      },
      (response) => {
        finalUrl = response.url || url;
        const mime = (response.headers.get("content-type") || "")
          .split(";")[0]
          .toLowerCase();
        const pathname = new URL(finalUrl).pathname;
        if (/mpegurl/.test(mime) || /\.m3u8$/i.test(pathname)) return true;
        const suffix =
          /\.(mp4|m4v|mkv|webm|mov|ts|mpg|mpeg|avi|flv|mp3|m4a|aac|ogg)$/i.exec(
            pathname,
          )?.[1];
        const mimeExt: Record<string, string> = {
          "video/mp4": "mp4",
          "application/mp4": "mp4",
          "video/webm": "webm",
          "video/x-matroska": "mkv",
          "video/mp2t": "ts",
          "video/quicktime": "mov",
          "audio/mpeg": "mp3",
          "audio/mp4": "m4a",
        };
        const ext = suffix?.toLowerCase() || mimeExt[mime];
        if (!ext || /(?:html|json|xml)/.test(mime)) throw new Error("format");
        file = {
          ext,
          url,
          size: Number(response.headers.get("content-length")) || undefined,
        };
        return false;
      },
      undefined,
      verified,
    );
    if (file) {
      if (verified) throw new Error("format");
      return file;
    }
    const playlist = parsePlaylist(text + decoder.decode(), finalUrl);
    if ("variant" in playlist) {
      url = playlist.variant;
      continue;
    }
    if (root && (!playlist.assets.every((asset) => signedRelayUrl(asset.url)) ||
      !playlist.segments.every((asset) => {
        const segment = mirrorScope(asset.url)?.Segment;
        return segment?.playlist === root && /^[0-9a-f]{64}$/.test(segment.sha256);
      }))) throw new Error("format");
    return { ext: "zip", url, playlist, verified };
  }
  throw new Error("format");
}

async function exportEpisode(
  plan: Plan,
  disk: Disk,
  signal: AbortSignal,
  update: (p: Progress) => void,
  format: ExportFormat,
) {
  let bytes = 0,
    part = 0,
    lastUpdate = 0;
  const joined = format === "ts" || format === "mp4" ? plan.playlist?.transportStream : undefined;
  const parts = joined?.length ?? plan.playlist?.assets.length ?? 1;
  const report = (retry = false) => {
    lastUpdate = Date.now();
    update({ bytes, part, parts, retry });
  };
  async function copy(
    url: string,
    target: { write: Disk["write"]; reset: () => Promise<void> },
  ) {
    const start = bytes;
    await transfer(
      url,
      signal,
      {
        write: async (data) => {
          await target.write(data);
          bytes += data.length;
          if (Date.now() - lastUpdate >= 200) report();
        },
        reset: async () => {
          await target.reset();
          bytes = start;
          report();
        },
      },
      (response) => {
        if (
          /^(text\/html|application\/(json|xhtml\+xml))/.test(
            response.headers.get("content-type") || "",
          )
        )
          throw new Error("access");
        return true;
      },
      () => report(true),
      plan.verified,
    );
    part++;
    report();
  }
  if (joined) {
    const mp4 = format === "mp4" ? await import("./transmux").then(({ mp4Writer }) => mp4Writer(disk)) : undefined;
    let written = 0;
    for (const asset of joined) {
      signal.throwIfAborted();
      const start = written;
      let size = 0;
      const chunks: Uint8Array<ArrayBuffer>[] = [];
      await copy(asset.url, {
        write: async (data) => {
          for (let i = (188 - size % 188) % 188; i < data.length; i += 188) {
            if (data[i] !== 0x47) throw new Error("join");
          }
          size += data.length;
          if (mp4) {
            if (size > 32 * 1024 * 1024) throw new Error("join");
            chunks.push(data);
          } else await disk.write(data);
        },
        reset: async () => {
          size = 0;
          chunks.length = 0;
          if (!mp4) {
            await disk.truncate(start);
            await disk.seek(start);
          }
        },
      });
      if (!size || size % 188) throw new Error("join");
      if (mp4) await mp4(chunks);
      else written += size;
    }
  } else if (format === "ts" || format === "mp4") {
    throw new Error("join");
  } else if (plan.playlist) {
    const zip = new Zip(disk);
    const manifest = await zip.entry("index.m3u8");
    await manifest.write(new TextEncoder().encode(plan.playlist.manifest));
    await manifest.finish();
    for (const asset of plan.playlist.assets) {
      signal.throwIfAborted();
      const entry = await zip.entry(asset.name);
      await copy(asset.url, entry);
      await entry.finish();
    }
    await zip.finish();
  } else {
    await copy(plan.url, {
      write: (data) => disk.write(data),
      reset: async () => {
        await disk.truncate(0);
        await disk.seek(0);
      },
    });
  }
  signal.throwIfAborted();
}

type Destination = {
  disk: FileSystemWritableFileStream;
  commit: (signal: AbortSignal) => Promise<void>;
  discard: () => Promise<void>;
};
type Picker = (options: {
  suggestedName: string;
}) => Promise<FileSystemFileHandle>;
function picker() {
  return (window as Window & { showSaveFilePicker?: Picker })
    .showSaveFilePicker;
}
export function canStreamToDisk() {
  return !!(
    picker() ||
    (typeof navigator.storage?.getDirectory === "function" &&
      typeof FileSystemFileHandle !== "undefined" &&
      "createWritable" in FileSystemFileHandle.prototype)
  );
}
async function destination(filename: string, chosen?: FileSystemFileHandle): Promise<Destination> {
  const choose = picker();
  const handle = chosen ?? (choose && await choose.call(window, { suggestedName: filename }));
  if (handle) {
    const disk = await handle.createWritable();
    return {
      disk,
      commit: (signal) => { signal.throwIfAborted(); return disk.close(); },
      discard: () => disk.abort(),
    };
  }
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle("lune-exports", { create: true });
  // Recover staging files left behind when the browser or tab was closed.
  for await (const name of (
    dir as FileSystemDirectoryHandle & { keys(): AsyncIterable<string> }
  ).keys()) {
    const timestamp = /^(\d+)-/.exec(name)?.[1];
    if (timestamp && Date.now() - Number(timestamp) > 86400000)
      await dir.removeEntry(name).catch(() => {});
  }
  const name = `${Date.now()}-${crypto.randomUUID()}`;
  const temporary = await dir.getFileHandle(name, { create: true });
  const cleanup = () => dir.removeEntry(name).catch(() => {});
  const disk = await temporary.createWritable().catch(async (error) => {
    await cleanup();
    throw error;
  });
  return {
    disk,
    discard: async () => {
      try {
        await disk.abort();
      } finally {
        await cleanup();
      }
    },
    commit: async (signal) => {
      await disk.close();
      const file = await temporary.getFile();
      signal.throwIfAborted();
      const objectUrl = URL.createObjectURL(file);
      const link = document.createElement("a");
      link.href = objectUrl;
      link.download = filename;
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => {
        URL.revokeObjectURL(objectUrl);
        void cleanup();
      }, 120000);
    },
  };
}

export async function saveEpisode(
  plan: Plan, format: ExportFormat, filename: string, signal: AbortSignal,
  update: (progress: Progress) => void, finishing: () => void,
  handle?: FileSystemFileHandle,
) {
  const output = await destination(filename, handle);
  try {
    signal.throwIfAborted();
    await exportEpisode(plan, output.disk, signal, update, format);
    finishing();
    await output.commit(signal);
  } catch (error) {
    await output.discard().catch(() => {});
    throw error;
  }
}
