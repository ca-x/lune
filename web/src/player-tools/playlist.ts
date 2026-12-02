/** Keep every URL out of the offline manifest, including initialization sections and keys. */
export type Asset = { url: string; name: string };
export type Playlist = { manifest: string; assets: Asset[]; transportStream?: Asset[] };

export function mediaUrl(value: string, base: string): string {
  if (!value.trim() || value.includes("{$")) throw new Error("format");
  const url = new URL(value, base);
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.username ||
    url.password
  )
    throw new Error("format");
  return url.href;
}

export function parsePlaylist(
  text: string,
  base: string,
): Playlist | { variant: string } {
  const lines = text
    .trim()
    .split(/\r?\n/)
    .map((line) => line.trim());
  if (lines[0] !== "#EXTM3U" || lines.length > 50000) throw new Error("format");
  const variants: { url: string; bandwidth: number }[] = [];
  const externalGroups = new Set(
    lines
      .filter((l) => l.startsWith("#EXT-X-MEDIA:") && /[, :]URI="/.test(l))
      .map((l) => /\bGROUP-ID="([^"]+)"/.exec(l)?.[1]),
  );
  for (const [index, line] of lines.entries()) {
    if (!line.startsWith("#EXT-X-STREAM-INF:")) continue;
    const tracks = [...line.matchAll(/\b(?:AUDIO|VIDEO)="([^"]+)"/g)];
    if (tracks.some((m) => externalGroups.has(m[1]))) continue;
    const path = lines[index + 1];
    if (!path || path.startsWith("#")) throw new Error("format");
    const bandwidth =
      Number(/(?:[:,])BANDWIDTH=(\d+)/.exec(line)?.[1]) || Infinity;
    variants.push({ url: mediaUrl(path, base), bandwidth });
  }
  if (variants.length)
    return {
      variant: variants.sort((a, b) => a.bandwidth - b.bandwidth)[0].url,
    };
  if (lines.some((l) => l.startsWith("#EXT-X-STREAM-INF:")))
    throw new Error("tracks");
  if (!lines.includes("#EXT-X-ENDLIST")) throw new Error("live");
  const files = new Map<string, Asset>();
  function local(path: string, fallback: string) {
    const url = mediaUrl(path, base);
    const known = files.get(url);
    if (known) return known;
    if (files.size >= 8192) throw new Error("large");
    const extension =
      /\.(ts|aac|mp3|mp4|m4s|m4a|m4v|ac3|vtt)$/i
        .exec(new URL(url).pathname)?.[1]
        .toLowerCase() || fallback;
    const asset = { url, name: `media/${files.size + 1}.${extension}` };
    files.set(url, asset);
    return asset;
  }
  let segments = 0;
  const ordered: Asset[] = [];
  const canJoin = !lines.some((line) => /^#EXT-X-(?:KEY|MAP|BYTERANGE|DISCONTINUITY)(?:[:\-]|$)/.test(line));
  const fragmented = lines.some((line) => line.startsWith("#EXT-X-MAP:"));
  const manifest =
    lines
      .map((line) => {
        if (!line || line === "#EXTM3U") return line;
        if (!line.startsWith("#")) {
          segments++;
          const asset = local(line, fragmented ? "m4s" : "ts");
          if (canJoin) ordered.push(asset);
          return asset.name;
        }
        if (line.startsWith("#EXT-X-KEY:") || line.startsWith("#EXT-X-MAP:")) {
          const key = line.startsWith("#EXT-X-KEY:");
          if (key && line === "#EXT-X-KEY:METHOD=NONE") return line;
          if (
            key &&
            (!/[:,]METHOD=AES-128(?:,|$)/.test(line) ||
              (/KEYFORMAT=/.test(line) &&
                !/\bKEYFORMAT="identity"(?:,|$)/.test(line)))
          )
            throw new Error("protected");
          const uri = /([:,]URI=")([^"]+)(")/.exec(line);
          if (!uri || [...line.matchAll(/[:,]URI=/g)].length !== 1)
            throw new Error("format");
          return line.replace(
            uri[0],
            () => `${uri[1]}${local(uri[2], key ? "key" : "mp4").name}"`,
          );
        }
        if (
          /\bURI=|^#EXT-X-(?:DEFINE|PART|PRELOAD|SKIP|GAP|I-FRAMES-ONLY)/i.test(
            line,
          )
        )
          throw new Error("format");
        // Offline players also recognize non-HLS directives. Retain only playback metadata.
        return /^#(?:EXTINF|EXT-X-(?:VERSION|TARGETDURATION|MEDIA-SEQUENCE|DISCONTINUITY(?:-SEQUENCE)?|ENDLIST|PLAYLIST-TYPE|INDEPENDENT-SEGMENTS|BYTERANGE|PROGRAM-DATE-TIME|START|BITRATE))(?::|$)/.test(
          line,
        )
          ? line
          : "";
      })
      .join("\n") + "\n";
  if (!segments || !lines.some((l) => l.startsWith("#EXTINF:")))
    throw new Error("format");
  return {
    manifest,
    assets: [...files.values()],
    transportStream: canJoin && ordered.every((asset) => asset.name.endsWith(".ts")) ? ordered : undefined,
  };
}
