/** Cache LRU em memória para carregamento sob demanda (lazy) de capas via IPC `get_cover`. */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

const MAX_CACHED_COVERS = 80;
const cache = new Map<string, string | null>();
const inflight = new Map<string, Promise<string | null>>();

export function getCachedCover(fileId: string): string | null | undefined {
  if (!cache.has(fileId)) return undefined;
  const val = cache.get(fileId) ?? null;
  // Move para o fim (mais recente).
  cache.delete(fileId);
  cache.set(fileId, val);
  return val;
}

export function setCachedCover(fileId: string, url: string | null): void {
  if (cache.has(fileId)) cache.delete(fileId);
  cache.set(fileId, url);
  while (cache.size > MAX_CACHED_COVERS) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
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
