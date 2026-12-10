import { useEffect, useRef, useState } from "react";
import { BookmarkPlus, Pencil, Trash2 } from "lucide-react";
import type { Text } from "../PlayerTools";
import "./bookmarks.css";

type Bookmark = { time: number; note: string };
const limit = 100;
const noteLimit = 240;

function read(key: string): Bookmark[] {
  const raw = localStorage.getItem(key);
  if (!raw) return [];
  try {
    const values: unknown = JSON.parse(raw);
    if (!Array.isArray(values)) return [];
    const bookmarks = values.filter((item): item is Bookmark => item && Number.isSafeInteger(item.time) &&
      item.time >= 0 && typeof item.note === "string" && item.note.length <= noteLimit);
    return [...new Map(bookmarks.map((item) => [item.time, item])).values()]
      .slice(0, limit).sort((a, b) => a.time - b.time);
  } catch {
    return [];
  }
}

function timestamp(time: number) {
  const minutes = Math.floor(time / 60);
  const seconds = String(time % 60).padStart(2, "0");
  if (minutes < 60) return `${minutes}:${seconds}`;
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}:${seconds}`;
}

export function BookmarkPanel({ storageKey, video, t, onJump }: {
  storageKey: string;
  video: HTMLVideoElement | null;
  t: Text;
  onJump: () => void;
}) {
  const [marks, setMarks] = useState<Bookmark[]>([]);
  const [editing, setEditing] = useState<number>();
  const [draft, setDraft] = useState("");
  const [status, setStatus] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const unavailable = t("当前浏览器无法保存书签。", "This browser cannot store bookmarks.");
  useEffect(() => {
    function load() {
      try { setMarks(read(storageKey)); } catch { setStatus(unavailable); }
    }
    function changed(event: StorageEvent) {
      if (event.key === null || event.key === storageKey) load();
    }
    load();
    window.addEventListener("storage", changed);
    return () => window.removeEventListener("storage", changed);
  }, [storageKey, unavailable]);
  useEffect(() => { if (editing !== undefined) input.current?.focus({ preventScroll: true }); }, [editing]);

  function save(change: (current: Bookmark[]) => Bookmark[] | undefined) {
    try {
      const next = change(read(storageKey));
      if (!next) return false;
      if (next.length) localStorage.setItem(storageKey, JSON.stringify(next));
      else localStorage.removeItem(storageKey);
      setMarks(next);
      return true;
    } catch {
      setStatus(unavailable);
      return false;
    }
  }

  function edit(bookmark: Bookmark) {
    setEditing(bookmark.time);
    setDraft(bookmark.note);
  }
  function done() {
    setEditing(undefined);
    addButton.current?.focus({ preventScroll: true });
  }
  function add() {
    if (!video || !Number.isFinite(video.duration) || video.duration <= 0 || !Number.isFinite(video.currentTime)) {
      setStatus(t("视频准备好后即可添加书签。", "Bookmarks are available once the video is ready."));
      return;
    }
    const time = Math.floor(video.currentTime);
    setStatus("");
    const added = save((current) => {
      const existing = current.find((item) => item.time === time);
      if (existing) {
        edit(existing);
        return undefined;
      }
      if (current.length >= limit) {
        setStatus(t("本集最多保存 100 个书签。", "An episode can have up to 100 bookmarks."));
        return undefined;
      }
      return [...current, { time, note: "" }].sort((a, b) => a.time - b.time);
    });
    if (added) edit({ time, note: "" });
  }
  function seek(time: number) {
    if (video && Number.isFinite(video.duration) && time <= video.duration) {
      video.currentTime = time;
      onJump();
      video.focus({ preventScroll: true });
      return;
    }
    setStatus(t("当前视频暂时无法跳到该时间。", "Cannot seek to that time in this video."));
  }
  return <div className="pt-body pt-bookmarks">
    <div className="pt-bookmarks-header">
      <button type="button" ref={addButton} onClick={add}>
        <BookmarkPlus size={16} aria-hidden /> {t("记录当前时间", "Bookmark current time")}
      </button>
      <p>{t("书签保存在此浏览器。", "Bookmarks are saved in this browser.")}</p>
    </div>
    {marks.length > 0 && <ul className="pt-bookmark-list">
      {marks.map((mark) => {
        const time = timestamp(mark.time);
        return <li key={mark.time}>
          <div className="pt-bookmark-row">
            <button type="button" className="pt-bookmark-time" onClick={() => seek(mark.time)}
              aria-label={t(`跳到 ${time}${mark.note ? ` ${mark.note}` : ""}`, `Jump to ${time}${mark.note ? ` ${mark.note}` : ""}`)}>
              <span>{time}</span>{mark.note && <span>{mark.note}</span>}
            </button>
            <button type="button" aria-label={t(`编辑 ${time} 的笔记`, `Edit note at ${time}`)} onClick={() => edit(mark)}>
              <Pencil size={15} aria-hidden />
            </button>
            <button type="button" aria-label={t(`删除 ${time} 的书签`, `Delete bookmark at ${time}`)} onClick={() => {
              if (save((current) => current.filter((item) => item.time !== mark.time))) {
                if (editing === mark.time) done();
                else addButton.current?.focus({ preventScroll: true });
                setStatus(t("书签已删除。", "Bookmark deleted."));
              }
            }}>
              <Trash2 size={15} aria-hidden />
            </button>
          </div>
          {editing === mark.time && <form className="pt-bookmark-editor" onSubmit={(event) => {
            event.preventDefault();
            if (save((current) => current.map((item) => item.time === mark.time ? { ...item, note: draft.trim() } : item))) {
              done();
              setStatus(t("笔记已保存。", "Note saved."));
            }
          }}>
            <label>{t("笔记", "Note")}
              <input ref={input} value={draft} maxLength={noteLimit} onChange={(event) => setDraft(event.target.value)} />
            </label>
            <div>
              <button type="submit">{t("保存", "Save")}</button>
              <button type="button" onClick={done}>{t("取消", "Cancel")}</button>
            </div>
          </form>}
        </li>;
      })}
    </ul>}
    <p className="pt-bookmark-status" role="status">{status}</p>
  </div>;
}
