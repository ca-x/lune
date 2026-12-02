import mux, { type Fragment } from "mux.js";
import type { Disk } from "./zip";

export function mp4Writer(disk: Disk) {
  const transmuxer = new mux.mp4.Transmuxer();
  let header: Uint8Array | undefined;
  const fragments: Fragment[] = [];
  transmuxer.on("data", (fragment) => fragments.push(fragment));
  return async (chunks: Uint8Array[]) => {
    for (const bytes of chunks) transmuxer.push(bytes);
    transmuxer.flush();
    if (fragments.length !== 1 || !["video", "combined"].includes(fragments[0].type)) {
      throw new Error("join");
    }
    const { initSegment, data } = fragments[0];
    fragments.length = 0;
    const previous = header;
    if (!previous) {
      await disk.write(initSegment);
      header = initSegment;
    } else if (initSegment.length !== previous.length || initSegment.some((byte, i) => byte !== previous[i])) {
      throw new Error("join");
    }
    await disk.write(data);
  };
}
