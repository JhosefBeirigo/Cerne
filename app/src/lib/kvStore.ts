/**
 * Armazenamento chave-valor resiliente ao modo `incognito: true` do Tauri v2:
 * - No runtime Tauri (Desktop e Android): persiste exclusivamente em `app_settings` do SQLite
 *   (`ui.*`, `reader.*`, `meta.*`), nunca dependendo de `localStorage` efêmero.
 * - No modo navegador (`vite dev`): usa `localStorage`.
 */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

export async function getKvSetting(key: string, browserKey?: string): Promise<string | null> {
  if (isTauriRuntime()) {
    try {
      return await invokeCommand<string | null>('get_setting', { key });
    } catch {
      return null;
    }
  }
  try {
    return localStorage.getItem(browserKey ?? key);
  } catch {
    return null;
  }
}

export function setKvSetting(key: string, value: string, browserKey?: string): void {
  if (isTauriRuntime()) {
    void invokeCommand('set_setting', { key, value }).catch(() => {});
    return;
  }
  try {
    localStorage.setItem(browserKey ?? key, value);
  } catch {
    // ignore storage errors in browser mode
  }
}

export function getBrowserLocalStorageSync(key: string): string | null {
  if (isTauriRuntime()) return null;
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
