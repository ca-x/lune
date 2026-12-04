export function isLocalOnlyHost(host: string) {
  const name = host.toLowerCase().replace(/\.$/, "");
  return name === "localhost" || name.endsWith(".localhost") || /^127(?:\.\d+){3}$/.test(name) ||
    name === "[::1]" || name === "[::]" || name === "0.0.0.0";
}
