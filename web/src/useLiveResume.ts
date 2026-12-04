import { useMutation, useQuery } from "@tanstack/react-query";
import { api, ApiError, client, query } from "./api";

type ChannelIdentity = { source: string; channel: string };
type Resume = { resume: ChannelIdentity | null };
const endpoint = "/api/live/resume";

export function useLiveResume(user: string, enabled: boolean) {
  const queryKey = [endpoint, user];
  const url = query(endpoint, { expectedUser: user });
  const record = useQuery({
    queryKey,
    queryFn: ({ signal }) => api<Resume>(url, { signal }),
    enabled,
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
  const save = useMutation({
    scope: { id: url },
    // Keep this tab's starts in order, and do not queue offline writes for replay.
    networkMode: "always",
    mutationFn: (channel: ChannelIdentity) => api(url, {
      method: "PUT",
      body: JSON.stringify(channel),
      keepalive: true,
    }),
    onSuccess: () => {
      void client.invalidateQueries({ queryKey, exact: true });
    },
  });
  const accountChanged = [record.error, save.error].some(
    (error) => error instanceof ApiError && error.status === 409,
  );
  return { channel: record.isSuccess ? record.data.resume : null, remember: save.mutate, accountChanged };
}
