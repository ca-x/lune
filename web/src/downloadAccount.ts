import { skipToken, useQuery } from "@tanstack/react-query";
import { ApiError, client } from "./api";

const accountKey = (user: string) => ["download-account-changed", user];

export function isChangedDownloadAccount(error: unknown) {
  return (
    error instanceof ApiError &&
    error.status === 409 &&
    ["Active account changed", "当前登录账号已变更"].includes(error.message)
  );
}

export function recordDownloadAccountChange(user: string) {
  client.setQueryData(accountKey(user), true);
}

export function useDownloadAccountChanged(user: string) {
  return useQuery({
    queryKey: accountKey(user),
    queryFn: skipToken,
    initialData: false,
    staleTime: Infinity,
  }).data;
}
