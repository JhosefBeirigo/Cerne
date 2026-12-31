/**
 * Gerenciamento de capas:
 * - No runtime Tauri (Desktop e Android): usa o protocolo binário nativo `cerne-cover://`
 *   (zero Base64 no IPC, zero cópia na RAM do JS, cache HTTP nativo do WebView).
 * - No modo navegador (`vite dev`): mantém cache LRU em memória.
 * - Também provê redimensionamento de capas para thumbnails compactos (~360px) antes de salvar.
 */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

const IS_ANDROID = typeof navigator !== 'undefined' && /android/i.test(navigator.userAgent);
const IS_WINDOWS = typeof navigator !== 'undefined' && /windows/i.test(navigator.userAgent);
const MAX_CACHED_COVERS = IS_ANDROID ? 48 : 80;
const MAX_CACHED_BYTES = (IS_ANDROID ? 12 : 24) * 1024 * 1024;
const MAX_ENTRY_BYTES = 4 * 1024 * 1024;
const MAX_CONCURRENT_IPC = IS_ANDROID ? 2 : 4;

const cache = new Map<string, string | null>();
const inflight = new Map<string, Promise<string | null>>();
const versions = new Map<string, number>();
const failedProtocolVersion = new Map<string, number>();
let totalBytes = 0;

let activeIpc = 0;
const queue: Array<() => void> = [];

function runQueued<T>(fn: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      activeIpc++;
      fn()
        .then(resolve, reject)
        .finally(() => {
          activeIpc--;
          const next = queue.shift();
          if (next) next();
        });
    };
    if (activeIpc < MAX_CONCURRENT_IPC) {
      start();
    } else {
      queue.push(start);
    }
  });
}

function entryBytes(val: string | null): number {
  return val ? val.length : 0;
}

/** Retorna a URL do protocolo binário nativo do Tauri para a capa de `fileId`. */
export function getCoverProtocolUrl(fileId: string, version?: number): string | null {
  if (!isTauriRuntime() || !fileId) return null;
  const ver = Math.max(version ?? 0, versions.get(fileId) ?? 0);
  if (failedProtocolVersion.get(fileId) === ver) return null;
  const encoded = encodeURIComponent(fileId);
  const base =
    IS_ANDROID || IS_WINDOWS
      ? `http://cerne-cover.localhost/${encoded}`
      : `cerne-cover://localhost/${encoded}`;
  return ver > 0 ? `${base}?v=${ver}` : base;
}

export function getCachedCover(fileId: string, version?: number): string | null | undefined {
  if (isTauriRuntime()) {
    return getCoverProtocolUrl(fileId, version);
  }
  if (!cache.has(fileId)) return undefined;
  const val = cache.get(fileId) ?? null;
  cache.delete(fileId);
  cache.set(fileId, val);
  return val;
}

export function setCachedCover(fileId: string, url: string | null): void {
  if (isTauriRuntime()) {
    const nextVer = Math.max((versions.get(fileId) ?? 0) + 1, Date.now());
    versions.set(fileId, nextVer);
    if (url) {
      failedProtocolVersion.delete(fileId);
    } else {
      failedProtocolVersion.set(fileId, nextVer);
    }
    return;
  }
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

export function invalidateCachedCover(fileId: string, failedVersion?: number): void {
  if (isTauriRuntime()) {
    const ver = Math.max(failedVersion ?? 0, versions.get(fileId) ?? 0);
    failedProtocolVersion.set(fileId, ver);
    return;
  }
  versions.set(fileId, (versions.get(fileId) ?? 0) + 1);
  inflight.delete(fileId);
  if (!cache.has(fileId)) return;
  totalBytes = Math.max(0, totalBytes - entryBytes(cache.get(fileId) ?? null));
  cache.delete(fileId);
}

export function loadCoverLazy(fileId: string): Promise<string | null> {
  if (isTauriRuntime()) {
    return Promise.resolve(getCoverProtocolUrl(fileId));
  }
  const hit = getCachedCover(fileId);
  if (hit !== undefined) return Promise.resolve(hit);
  return Promise.resolve(null);
}

/** Fallback explícito via IPC (mantido apenas para compatibilidade pontual). */
export function loadCoverViaIpc(fileId: string): Promise<string | null> {
  if (!isTauriRuntime()) return Promise.resolve(null);
  const existing = inflight.get(fileId);
  if (existing) return existing;
  const myVersion = versions.get(fileId) ?? 0;
  const task = runQueued(() => invokeCommand<string | null>('get_cover', { fileId }))
    .then((url) => url ?? null)
    .catch(() => null)
    .finally(() => {
      if ((versions.get(fileId) ?? 0) === myVersion) {
        inflight.delete(fileId);
      }
    });
  inflight.set(fileId, task);
  return task;
}

/**
 * Redimensiona uma imagem `data:image/...` para thumbnail compacto (largura máxima `360px`)
 * antes de gravar no disco, reduzindo capas de 500 KB–4 MB para ~15–35 KB.
 */
export function resizeCoverDataUrl(
  dataUrl: string,
  maxWidth = 360,
  quality = 0.82,
): Promise<string> {
  if (!dataUrl || !dataUrl.startsWith('data:image/')) {
    return Promise.resolve(dataUrl);
  }
  // Se já for muito pequena (< 24 KB), não vale recomprimir.
  if (dataUrl.length < 24 * 1024) {
    return Promise.resolve(dataUrl);
  }
  if (typeof document === 'undefined' || typeof Image === 'undefined') {
    return Promise.resolve(dataUrl);
  }
  return new Promise<string>((resolve) => {
    const img = new Image();
    img.onload = () => {
      try {
        const w = img.naturalWidth || img.width;
        const h = img.naturalHeight || img.height;
        if (!w || !h) {
          resolve(dataUrl);
          return;
        }
        const scale = w > maxWidth ? maxWidth / w : 1;
        const targetW = Math.max(1, Math.round(w * scale));
        const targetH = Math.max(1, Math.round(h * scale));
        const canvas = document.createElement('canvas');
        canvas.width = targetW;
        canvas.height = targetH;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          resolve(dataUrl);
          return;
        }
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(img, 0, 0, targetW, targetH);

        let out = canvas.toDataURL('image/webp', quality);
        if (!out.startsWith('data:image/webp;base64,')) {
          out = canvas.toDataURL('image/jpeg', quality);
        }
        // Só substitui se realmente ficou menor ou reduziu dimensão.
        if (out.startsWith('data:image/') && (out.length < dataUrl.length || scale < 1)) {
          resolve(out);
        } else {
          resolve(dataUrl);
        }
      } catch {
        resolve(dataUrl);
      }
    };
    img.onerror = () => resolve(dataUrl);
    img.src = dataUrl;
  });
}
