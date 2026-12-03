import { saveEpisode, type Plan, type Progress } from "./offline";
import { transfer } from "./transfer";

type Stored = { file: FileSystemFileHandle } | { folder: FileSystemDirectoryHandle };
export type LocalVideo = { url: string; playlist: boolean; dispose: () => void };
type Picker = (options: { mode: "readwrite" }) => Promise<FileSystemDirectoryHandle>;
const chooseDirectory = () => (window as Window & { showDirectoryPicker?: Picker }).showDirectoryPicker;
export const canSaveFolder = () => window.isSecureContext && !!chooseDirectory() && typeof indexedDB !== "undefined";
export const localVideoKey = (account: string, source: string, id: string, episode: number) =>
  JSON.stringify([account, source, id, episode]);

function index(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open("lune-offline-folders", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("videos");
    request.onerror = () => reject(request.error);
    request.onsuccess = () => resolve(request.result);
  });
}

async function stored(key: string, output?: Stored): Promise<Stored | undefined> {
  const db = await index();
  try {
    return await new Promise((resolve, reject) => {
      const transaction = db.transaction("videos", output ? "readwrite" : "readonly");
      const collection = transaction.objectStore("videos");
      const request = output ? collection.put(output, key) : collection.get(key);
      transaction.oncomplete = () => resolve(output ? undefined : request.result);
      transaction.onabort = () => reject(transaction.error);
    });
  } finally { db.close(); }
}

export async function saveToFolder(
  key: string, plan: Plan, filename: string, signal: AbortSignal,
  update: (progress: Progress) => void, finishing: () => void,
) {
  const choose = chooseDirectory();
  if (!choose) throw new Error("disk");
  const root = await choose.call(window, { mode: "readwrite" });
  signal.throwIfAborted();
  const name = `${filename.replace(/\.[^.]+$/, "").slice(0, 108)} (${crypto.randomUUID().slice(0, 8)})`;
  const folder = await root.getDirectoryHandle(name, { create: true });
  let output: Stored;
  try {
    if (plan.playlist) {
      const media = await folder.getDirectoryHandle("media", { create: true });
      let bytes = 0, part = 0, lastReported = 0;
      const parts = plan.playlist.assets.length;
      const report = (retry: boolean) => { lastReported = Date.now(); update({ bytes, part, parts, retry }); };
      for (const asset of plan.playlist.assets) {
        signal.throwIfAborted();
        const file = await media.getFileHandle(asset.name.slice("media/".length), { create: true });
        const disk = await file.createWritable();
        const start = bytes;
        try {
          await transfer(asset.url, signal, {
            write: async (chunk) => {
              await disk.write(chunk);
              bytes += chunk.length;
              if (Date.now() - lastReported >= 200) report(false);
            },
            reset: async () => { await disk.truncate(0); await disk.seek(0); bytes = start; },
          }, (response) => {
            if (/^(text\/html|application\/(json|xhtml\+xml))/.test(response.headers.get("content-type") || "")) throw new Error("access");
            return true;
          }, () => report(true), plan.verified);
          await disk.close();
        } catch (error) {
          await disk.abort().catch(() => {});
          throw error;
        }
        part++;
        report(false);
      }
      finishing();
      const manifest = await folder.getFileHandle("index.m3u8", { create: true }).then((file) => file.createWritable());
      await manifest.write(plan.playlist.manifest);
      await manifest.close();
      output = { folder };
    } else {
      const handle = await folder.getFileHandle(`${name}.${plan.ext}`, { create: true });
      await saveEpisode(plan, "original", filename, signal, update, finishing, handle);
      output = { file: handle };
    }
    signal.throwIfAborted();
    await stored(key, output);
  } catch (error) {
    await root.removeEntry(name, { recursive: true }).catch(() => {});
    throw error;
  }
}

export async function readLocalVideo(key: string): Promise<LocalVideo | undefined> {
  if (!canSaveFolder()) return;
  const urls: string[] = [];
  const dispose = () => urls.splice(0).forEach((url) => URL.revokeObjectURL(url));
  const blobUrl = (file: Blob) => {
    const url = URL.createObjectURL(file);
    urls.push(url);
    return url;
  };
  try {
    const item = await stored(key);
    if (!item) return;
    const handle = "file" in item ? item.file : item.folder;
    if (!("queryPermission" in handle) || typeof handle.queryPermission !== "function"
      || await handle.queryPermission({ mode: "read" }) !== "granted") return;
    if ("file" in item) {
      const file = await item.file.getFile();
      if (!file.size) return;
      return { url: blobUrl(file), playlist: false, dispose };
    }
    const folder = item.folder;
    const manifest = await folder.getFileHandle("index.m3u8").then((entry) => entry.getFile());
    if (manifest.size > 2 * 1024 * 1024) return;
    const lines = (await manifest.text()).split(/\r?\n/).map((line) => line.trim());
    if (lines[0] !== "#EXTM3U" || !lines.includes("#EXT-X-ENDLIST")) return;
    const paths = new Set<string>();
    const wanted = (path: string) => {
      if (!/^media\/\d+\.[a-z0-9]+$/.test(path)) throw new Error("format");
      paths.add(path);
      return path;
    };
    for (const line of lines) {
      if (line && !line.startsWith("#")) wanted(line);
      if (/\bURI=/i.test(line)) {
        const urls = Array.from(line.matchAll(/(?:[:,])URI="([^"]+)"/g));
        if (urls.length !== 1 || !/^#EXT-X-(KEY|MAP):/.test(line)) return;
        wanted(urls[0][1]);
      }
    }
    if (!paths.size || paths.size > 8192) return;
    const media = await folder.getDirectoryHandle("media");
    const files = await Promise.all([...paths].map(async (path) => {
      const data = await media.getFileHandle(path.slice("media/".length)).then((file) => file.getFile());
      if (!data.size) throw new Error("disk");
      return [path, data] as const;
    }));
    const assets = new Map(files.map(([path, file]) => [path, blobUrl(file)]));
    const playlist = lines.map((line) => assets.get(line) ?? line.replace(/(\bURI=")([^"]+)(")/g,
      (_, start: string, path: string, end: string) => `${start}${assets.get(path)}${end}`)).join("\n");
    return { url: blobUrl(new Blob([playlist], { type: "application/vnd.apple.mpegurl" })), playlist: true, dispose };
  } catch {
    dispose();
  }
}
