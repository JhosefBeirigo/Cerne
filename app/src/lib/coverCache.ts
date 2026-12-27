/** Cache LRU em memória (por contagem e bytes) para carregamento sob demanda (lazy) de capas via IPC `get_cover`. */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

const MAX_CACHED_COVERS = 80;
const MAX_CACHED_BYTES = 24 * 1024 * 1024; // 24 MiB aproximados
const MAX_ENTRY_BYTES = 4 * 1024 * 1024; // ignora capas individuais gigantes
const cache = new Map<string, string | null>();
const inflight = new Map<string, Promise<string | null>>();
const versions = new Map<string, number>();
let totalBytes = 0;

function entryBytes(val: string | null): number {
  return val ? val.length : 0; // strings base64 são ASCII (1 byte/char no V8/JSC)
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
  const size = entryBytes(url);
  if (size > MAX_ENTRY_BYTES) return;

  cache.set(fileId, url);
  totalBytes += size;
  while (cache.size > MAX_CACHED_COVERS || (cache.size > 1 && totalBytes > MAX_CACHED_BYTES)) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    totalBytes = Math.max(0, totalBytes - entryBytes(cache.get(oldest) ?? null));
    cache.delete(oldest);
  }
}

export function invalidateCachedCover(fileId: string): void {
  versions.set(fileId, (versions.get(fileId) ?? 0) + 1);
  inflight.delete(fileId);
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

  const myVersion = versions.get(fileId) ?? 0;
  const task = invokeCommand<string | null>('get_cover', { fileId })
    .then((url) => {
      const normalized = url ?? null;
      if ((versions.get(fileId) ?? 0) === myVersion) {
        setCachedCover(fileId, normalized);
      }
      return normalized;
    })
    .catch(() => null)
    .finally(() => {
      if ((versions.get(fileId) ?? 0) === myVersion) {
        inflight.delete(fileId);
      }
    });

  inflight.set(fileId, task);
  return task;
}
