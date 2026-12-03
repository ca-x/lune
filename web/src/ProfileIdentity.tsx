import { useQuery } from "@tanstack/react-query";
import { CircleUserRound } from "lucide-react";
import { api, ApiError, type Session } from "./api";

export type PersonalProfile = {
  username: string;
  loginName: string;
  canRename: boolean;
  providerNameConflict: boolean;
  usernameSuggestions: string[];
  accountKey: string;
  nickname: string | null;
  /** Pixel-only PNG, encoded by the server. */
  avatar: string | null;
  canSetPassword: boolean;
  reconnectProvider: boolean;
};
export const profilePath = "/api/user/profile";
export const profileKey = (username: string) =>
  [profilePath, username] as const;
export function useProfile(user: Session) {
  return useQuery({
    queryKey: profileKey(user.username),
    queryFn: async ({ signal }) => {
      const profile = await api<PersonalProfile>(profilePath, { signal });
      if (profile.username !== user.username)
        throw new ApiError("登录用户已切换", 409);
      return profile;
    },
    refetchOnWindowFocus: "always",
  });
}
export function ProfileName({ user }: { user: Session }) {
  const profile = useProfile(user).data;
  return <bdi>{profile?.nickname || profile?.loginName || user.username}</bdi>;
}
export function ProfileAvatar({
  user,
  size = 24,
}: {
  user: Session;
  size?: number;
}) {
  const avatar = useProfile(user).data?.avatar;
  return avatar ? (
    <img
      src={`data:image/png;base64,${avatar}`}
      width={size}
      height={size}
      alt=""
      style={{ objectFit: "cover", borderRadius: "50%", flexShrink: 0 }}
    />
  ) : (
    <CircleUserRound size={size} aria-hidden="true" />
  );
}
