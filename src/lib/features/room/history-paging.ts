import { CoreError } from '#src/transport';

/** Pace historyPage RPC starts. A page can be empty or satisfied entirely by the index. */
export const historyRates = [0, 1, 2, 5, 10] as const;
export type HistoryRate = (typeof historyRates)[number];

function limitDelay(error: unknown, attempt: number): number | null {
  if (!error || typeof error !== 'object') return null;
  const failure = (error instanceof CoreError ? error.detail : error) as {
    code?: string;
    retry_after_ms?: number;
    report?: { http?: { status?: number } };
  };
  if (failure.code !== 'rate_limited' && failure.report?.http?.status !== 429) return null;
  const requested = failure.retry_after_ms;
  return Math.max(
    1000 * 2 ** attempt,
    typeof requested === 'number' && Number.isFinite(requested) ? requested : 0
  );
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    function finish() {
      clearTimeout(timer);
      signal.removeEventListener('abort', finish);
      resolve();
    }
    const timer = setTimeout(finish, Math.ceil(ms));
    signal.addEventListener('abort', finish, { once: true });
  });
}

/** Keep the server cooldown across cancellations and room changes in the same panel. */
export class HistoryPacer {
  #last = -Infinity;
  #until = 0;

  async read<T>(
    rate: HistoryRate,
    signal: AbortSignal,
    request: () => Promise<T>,
    onWait: (ms: number) => void
  ): Promise<T | null> {
    const interval = rate === 0 ? 0 : 1000 / rate;
    for (let attempt = 0; ; attempt++) {
      while (!signal.aborted) {
        const wait = Math.max(this.#until, this.#last + interval) - performance.now();
        if (wait <= 0) break;
        if (wait > 60_000) throw new Error('History rate limit exceeds one minute');
        await pause(wait, signal);
      }
      if (signal.aborted) return null;
      this.#last = performance.now();
      try {
        return await request();
      } catch (error) {
        const delay = limitDelay(error, attempt);
        if (delay === null) throw error;
        this.#until = Math.max(this.#until, performance.now() + delay);
        if (attempt >= 2 || delay > 60_000) throw error;
        onWait(delay);
      }
    }
  }
}

/** Bound synchronous work even if a worker returns immediately from memory. */
export function historyYield(): Promise<void> {
  // Use an ordinary task. Repeated high-priority scheduler.yield continuations
  // can starve timers when the worker resolves immediately.
  return new Promise<void>((resolve) => {
    if (typeof MessageChannel === 'undefined') {
      setTimeout(resolve, 0);
      return;
    }
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      port1.close();
      port2.close();
      resolve();
    };
    port2.postMessage(null);
  });
}
