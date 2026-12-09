// Start one request immediately and admit another only while earlier work is still pending.
// An early result leaves a settle window for samples already in flight to affect the rank,
// so the choice compares several sources instead of taking whichever answered first.
export function prepareCandidates<T>(
  candidates: T[],
  concurrency: number,
  signal: AbortSignal,
  sample: (candidate: T, signal: AbortSignal) => Promise<boolean>,
  admissionMs = 100,
  settleMs = 100,
) {
  return new Promise<void>((resolve) => {
    const work = new AbortController();
    let next = 0,
      active = 0,
      found = false;
    let admission: number | undefined, settle: number | undefined;
    function finish() {
      window.clearTimeout(admission);
      window.clearTimeout(settle);
      signal.removeEventListener("abort", finish);
      work.abort();
      resolve();
    }
    function schedule() {
      window.clearTimeout(admission);
      if (!active && (found || next === candidates.length)) return finish();
      if (!found && next < candidates.length && active < concurrency) {
        if (!active) launch();
        else admission = window.setTimeout(launch, admissionMs);
      }
    }
    function launch() {
      active++;
      void sample(candidates[next++], work.signal)
        .catch(() => false)
        .then((success) => {
          if (work.signal.aborted) return;
          active--;
          if (success && !found) {
            found = true;
            settle = window.setTimeout(finish, settleMs);
          }
          schedule();
        });
      schedule();
    }
    if (signal.aborted) return finish();
    signal.addEventListener("abort", finish, { once: true });
    schedule();
  });
}
