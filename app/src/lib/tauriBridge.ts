/** Ponte tipada e segura entre o frontend React e os comandos IPC do Tauri v2.
 *  Quando rodando em navegador comum (`npm run dev`), detecta ausência de `__TAURI_INTERNALS__`.
 */

export type CerneCommand =
  | 'list_library'
  | 'search_library'
  | 'create_folder'
  | 'rename_folder'
  | 'delete_folder'
  | 'create_note'
  | 'read_note_content'
  | 'update_note'
  | 'rename_document'
  | 'move_document'
  | 'trash_document'
  | 'restore_document'
  | 'delete_document'
  | 'get_setting'
  | 'set_setting'
  | 'vault_status'
  | 'vault_setup'
  | 'vault_unlock_password'
  | 'vault_unlock_recovery'
  | 'vault_lock';

interface TauriInternals {
  invoke<T>(cmd: CerneCommand, args?: Record<string, unknown>): Promise<T>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && typeof window.__TAURI_INTERNALS__?.invoke === 'function';
}

export async function invokeCommand<T>(
  cmd: CerneCommand,
  args?: Record<string, unknown>,
): Promise<T> {
  if (typeof window === 'undefined' || typeof window.__TAURI_INTERNALS__?.invoke !== 'function') {
    throw new Error('Runtime Tauri indisponível.');
  }
  return window.__TAURI_INTERNALS__.invoke<T>(cmd, args);
}
