/** Cache LRU em memória (por contagem e bytes) para carregamento sob demanda (lazy) de capas via IPC `get_cover`. */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

const MAX_CACHED_COVERS = 80;
const MAX_CACHED_BYTES = 24 * 1024 * 1024; // 24 MiB em strings base64
const cache = new Map<string, string | null>();
const inflight = new Map<string, Promise<string | null>>();
let totalBytes = 0;

function entryBytes(val: string | null): number {
  return val ? val.length * 2 : 0; // UTF-16 aproximado
}

export function getCachedCover(fileId: string): string | null | undefined {
  if (!cache.has(fileId)) return undefined;
  const val = cache.get(fileId) ?? null;
  cache.delete(fileId);
  cache.set(fileId, val);
  return val;
}

export function setCachedCover(fileId: string, url: string | null): void {
  if (cache.has(fileId)) {
    totalBytes = Math.max(0, totalBytes - entryBytes(cache.get(fileId) ?? null));
    cache.delete(fileId);
  }
  cache.set(fileId, url);
  totalBytes += entryBytes(url);
  while (cache.size > MAX_CACHED_COVERS || (cache.size > 4 && totalBytes > MAX_CACHED_BYTES)) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    totalBytes = Math.max(0, totalBytes - entryBytes(cache.get(oldest) ?? null));
    cache.delete(oldest);
  }
}

export function invalidateCachedCover(fileId: string): void {
  if (!cache.has(fileId)) return;
  totalBytes = Math.max(0, totalBytes - entryBytes(cache.get(fileId) ?? null));
  cache.delete(fileId);
}

export function loadCoverLazy(fileId: string): Promise<string | null> {
  const hit = getCachedCover(fileId);
  if (hit !== undefined) return Promise.resolve(hit);
  if (!isTauriRuntime()) return Promise.resolve(null);
  const existing = inflight.get(fileId);
  if (existing) return existing;

  const task = invokeCommand<string | null>('get_cover', { fileId })
    .then((url) => {
      const normalized = url ?? null;
      setCachedCover(fileId, normalized);
      return normalized;
    })
    .catch(() => null)
    .finally(() => {
      inflight.delete(fileId);
    });

  inflight.set(fileId, task);
  return task;
}
