import { useQueries } from "@tanstack/react-query";
import { api, query } from "./api";
import { usePlugins } from "./plugins";

type CloudDrive = "dropbox" | "pan123";
export const cloudDriveNames: Record<CloudDrive, readonly [string, string]> = {
  dropbox: ["Dropbox", "Dropbox"],
  pan123: ["123 云盘", "123 Cloud Drive"],
};

type InstanceList = { instances: { id: string; name: string }[] };
const cloudDrives = Object.keys(cloudDriveNames) as CloudDrive[];

export function cloudDriveDestination(kind: CloudDrive) {
  return query("/discover", { drive: kind });
}

export function useCloudDriveChannels() {
  const { list, permissions, user } = usePlugins();
  const enabled = (kind: CloudDrive) => permissions?.enabled.has(kind) === true;
  const instances = useQueries({
    queries: cloudDrives.map((kind) => ({
      queryKey: ["file-library", user, kind, "instances", "available"],
      enabled: enabled(kind),
      queryFn: ({ signal }: { signal: AbortSignal }) => api<InstanceList>(
        query(`/api/file-library/${kind}/instances`, { expectedUser: user, availableOnly: "true" }),
        { signal },
      ),
      staleTime: 30_000,
      retry: false,
    })),
  });
  return cloudDrives.map((kind, index) => ({
    kind,
    checking: list.isPending || (enabled(kind) && instances[index].isPending),
    accounts: enabled(kind) && instances[index].isSuccess ? instances[index].data.instances : [],
  }));
}
