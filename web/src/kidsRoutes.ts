const childRoutes = new Set(["/kids", "/kids/search", "/kids/play", "/kids/favorites", "/kids/history"]);
const previousRoutes = new Map([
  ["/", "/kids"],
  ["/source-browser", "/kids"],
  ["/search", "/kids/search"],
  ["/play", "/kids/play"],
  ["/favorites", "/kids/favorites"],
  ["/history", "/kids/history"],
]);

export function kidsDestination(pathname: string, search: string, hash: string) {
  const path = pathname.toLowerCase().replace(/\/+$/u, "") || "/";
  const target = childRoutes.has(path) ? path : previousRoutes.get(path);
  return target ? target + search + hash : "/kids";
}
