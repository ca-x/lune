import { mediaUrl, parsePlaylist, type Playlist } from "./playlist";
import { transfer } from "./transfer";
import { Zip, type Disk } from "./zip";

export type Plan = {
  ext: string;
  url: string;
  playlist?: Playlist;
  size?: number;
};
export type Progress = {
  bytes: number;
  part: number;
  parts: number;
  retry: boolean;
};
export async function prepare(
  input: string,
  signal: AbortSignal,
): Promise<Plan> {
  let url = mediaUrl(input, location.href);
  for (let depth = 0; depth < 4; depth++) {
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
    );
    if (file) return file;
    const playlist = parsePlaylist(text + decoder.decode(), finalUrl);
    if ("variant" in playlist) {
      url = playlist.variant;
      continue;
    }
    return { ext: "zip", url, playlist };
  }
  throw new Error("format");
}

export async function exportEpisode(
  plan: Plan,
  disk: Disk,
  signal: AbortSignal,
  update: (p: Progress) => void,
) {
  let bytes = 0,
    part = 0,
    lastUpdate = 0;
  const parts = plan.playlist?.assets.length || 1;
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
    );
    part++;
    report();
  }
  if (plan.playlist) {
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
  commit: () => Promise<void>;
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
export async function destination(filename: string): Promise<Destination> {
  const choose = picker();
  if (choose) {
    const handle = await choose.call(window, { suggestedName: filename });
    const disk = await handle.createWritable();
    return { disk, commit: () => disk.close(), discard: () => disk.abort() };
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
  const handle = await dir.getFileHandle(name, { create: true });
  const cleanup = () => dir.removeEntry(name).catch(() => {});
  const disk = await handle.createWritable().catch(async (error) => {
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
    commit: async () => {
      await disk.close();
      const objectUrl = URL.createObjectURL(await handle.getFile());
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
