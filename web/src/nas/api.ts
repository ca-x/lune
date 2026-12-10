import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api";
import { usePlugins } from "../plugins";
import { useText } from "../preferences";

export type Source = { id: string; name: string };
export type Connection = Source & {
  kind: "mount" | "webdav" | "smb";
  address: string;
  username: string;
  hasPassword: boolean;
};
export type SeriesSummary = { id: string; title: string; count: number; metadataId: string };
export type Item = {
  id: string;
  sourceId: string;
  parentId: string | null;
  name: string;
  displayTitle?: string | null;
  year?: number | null;
  series?: SeriesSummary | null;
  kind: "folder" | "video" | "audio";
  size: number | null;
  poster?: string | null;
  metadata?: { doubanId: string } | null;
};
export const sourcesPath = "/api/nas/admin/sources";
export const sourcePath = (id: string) =>
  `${sourcesPath}/${encodeURIComponent(id)}`;

export function useNasRead<T>(group: string, path: string, scope?: boolean) {
  const { user } = usePlugins();
  return useQuery({
    queryKey: ["nas-library", user, group, path, scope],
    queryFn: ({ signal }) => api<T>(path, { signal, cache: "no-store" }),
    enabled: !!path,
    retry: false,
  });
}

export function useNasWrite() {
  const active = useRef<AbortController | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<unknown>();
  useEffect(() => () => active.current?.abort(), []);
  async function submit<T = unknown>(path: string, method: string, body?: unknown): Promise<T | undefined> {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    setPending(true);
    setError(undefined);
    try {
      const result = await api<T>(path, {
        method,
        signal: request.signal,
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      if (!request.signal.aborted) return result;
    } catch (e) {
      if (!request.signal.aborted) setError(e);
    } finally {
      active.current = null;
      if (!request.signal.aborted) setPending(false);
    }
  }
  return { pending, error, submit, resetError: () => setError(undefined) };
}

export function useNasError() {
  const t = useText();
  return (error: unknown) => {
    switch (error instanceof ApiError ? error.status : 0) {
      case 400:
        return t(
          "请检查输入的地址和连接设置。",
          "Check the address and connection settings.",
        );
      case 401:
        return t("登录已过期。", "Your session has expired.");
      case 403:
        return t(
          "当前账号无权执行此操作。",
          "This account does not have permission for this action.",
        );
      case 404:
        return t(
          "来源或文件已不存在。",
          "This source or file is no longer available.",
        );
      case 409:
        return t(
          "来源正在扫描或已更改，请刷新后再试。",
          "The source is being scanned or has changed. Refresh and try again.",
        );
      case 502:
        return t(
          "无法读取来源，请检查连接地址、凭据和读取权限。",
          "Could not read the source. Check its address, credentials and read permissions.",
        );
      case 504:
        return t(
          "来源响应超时，请稍后重试。",
          "The source timed out. Try again later.",
        );
      default:
        return t(
          "请求失败，请检查网络后重试。",
          "The request failed. Check your connection and try again.",
        );
    }
  };
}
