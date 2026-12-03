import { useQuery } from "@tanstack/react-query";
import { api, query } from "./api";

export const mediaTypes = ["movie", "series", "animation", "short-drama"] as const;
export type MediaType = typeof mediaTypes[number];

export const mediaLabels: Record<MediaType, [string, string]> = {
  movie: ["电影", "Movies"],
  series: ["剧集", "Series"],
  animation: ["动漫", "Animation"],
  "short-drama": ["短剧", "Short dramas"],
};

type ChildContent = { allowedTypes: MediaType[]; suggestedKeywords: string[]; revision: string };

export function useChildContent(user?: string) {
  return useQuery({
    queryKey: ["/api/parental-control/content", user],
    queryFn: ({ signal }) => api<ChildContent>(query("/api/parental-control/content", { expectedUser: user }), { cache: "no-store", signal }),
    enabled: !!user,
    staleTime: 0,
    refetchInterval: 5_000,
    refetchOnWindowFocus: "always",
    retry: false,
  });
}
