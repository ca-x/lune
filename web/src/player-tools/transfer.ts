/** A single backpressured reader. Retries roll back to the start of this resource unless
 * the origin supplies a validator and honors an exact byte-range continuation. */
export type Transfer = {
  write: (bytes: Uint8Array<ArrayBuffer>) => Promise<void>;
  reset: () => Promise<void>;
};
export type VerifiedRelay = { saveData: () => boolean };
class Temporary extends Error {}
function delay(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    signal.throwIfAborted();
    const cancel = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", cancel);
      resolve();
    }, ms);
    signal.addEventListener("abort", cancel, { once: true });
  });
}
export async function transfer(
  url: string,
  signal: AbortSignal,
  target: Transfer,
  inspect?: (response: Response) => boolean,
  onRetry?: () => void,
  verified?: VerifiedRelay,
) {
  let offset = 0,
    validator = "",
    total: number | null = null;
  for (let attempt = 0; ; attempt++) {
    signal.throwIfAborted();
    const idle = new AbortController();
    const cancel = () => idle.abort(signal.reason);
    signal.addEventListener("abort", cancel, { once: true });
    let timer: ReturnType<typeof setTimeout>;
    const arm = () => {
      clearTimeout(timer);
      timer = setTimeout(() => idle.abort(), 25000);
    };
    try {
      // Verified segments use the relay's full GET path, also after a dropped response.
      const resume = !verified && offset > 0 && !!validator;
      let headers: HeadersInit | undefined;
      if (resume) headers = { Range: `bytes=${offset}-`, "If-Range": validator };
      else if (verified?.saveData()) headers = { "Save-Data": "on" };
      arm();
      const response = await fetch(url, {
        signal: idle.signal,
        headers,
        credentials: "same-origin",
        cache: "no-store",
        referrerPolicy: "no-referrer",
        redirect: verified ? "error" : "follow",
      }).catch(() => {
        throw new Temporary();
      });
      if ([408, 425, 429].includes(response.status) || response.status >= 500)
        throw new Temporary();
      if (!response.ok || !response.body) throw new Error("access");
      if (response.status === 206) {
        const range = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(
          response.headers.get("content-range") || "",
        );
        if (
          !resume ||
          !range ||
          Number(range[1]) !== offset ||
          Number(range[2]) + 1 !== Number(range[3]) ||
          (total !== null && total !== Number(range[3]))
        )
          throw new Error("range");
        const returned = response.headers.get(
          validator.startsWith('"') ? "etag" : "last-modified",
        );
        if (returned && returned !== validator) throw new Error("range");
        total = Number(range[3]);
      } else {
        if (offset) {
          await target.reset();
          offset = 0;
        }
        const tag = response.headers.get("etag");
        const encoded = response.headers.get("content-encoding");
        const length = response.headers.get("content-length");
        total = length !== null && !encoded ? Number(length) : null;
        validator = !encoded
          ? tag && !tag.startsWith("W/")
            ? tag
            : response.headers.get("last-modified") || ""
          : "";
      }
      if (inspect && !inspect(response)) return;
      const reader = response.body.getReader();
      try {
        while (true) {
          arm();
          const { done, value } = await reader.read().catch(() => {
            throw new Temporary();
          });
          clearTimeout(timer!);
          if (done) break;
          signal.throwIfAborted();
          await target.write(value);
          offset += value.byteLength;
        }
      } finally {
        reader.releaseLock();
      }
      if (!offset || (total !== null && total !== offset))
        throw new Temporary();
      return;
    } catch (error) {
      signal.throwIfAborted();
      if (!(error instanceof Temporary)) throw error;
      if (attempt >= 3) throw new Error("network");
    } finally {
      clearTimeout(timer!);
      idle.abort();
      signal.removeEventListener("abort", cancel);
    }
    onRetry?.();
    await delay(500 * 2 ** attempt, signal);
  }
}
