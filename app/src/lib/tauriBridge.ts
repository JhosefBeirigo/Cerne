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
  | 'import_file'
  | 'import_file_init'
  | 'import_file_chunk'
  | 'import_file_abort'
  | 'import_file_commit'
  | 'import_folder_dialog'
  | 'read_note_content'
  | 'read_document_bytes'
  | 'update_note'
  | 'update_reading_progress'
  | 'get_cover'
  | 'save_cover'
  | 'lookup_offline_word'
  | 'extract_pdf_cover_native'
  | 'pdf_page_count'
  | 'render_pdf_page'
  | 'rename_document'
  | 'move_document'
  | 'trash_document'
  | 'restore_document'
  | 'delete_document'
  | 'find_duplicates'
  | 'remove_duplicates'
  | 'sanitize_epub_chapter'
  | 'get_setting'
  | 'set_setting'
  | 'vault_status'
  | 'vault_setup'
  | 'vault_unlock_password'
  | 'vault_unlock_recovery'
  | 'vault_lock'
  | 'vault_list'
  | 'vault_put_file'
  | 'vault_put_file_commit'
  | 'vault_read_file'
  | 'vault_delete_entry'
  | 'gdrive_status'
  | 'gdrive_connect'
  | 'gdrive_disconnect'
  | 'gdrive_ensure_layout'
  | 'gdrive_sync_now'
  | 'webdav_status'
  | 'webdav_connect'
  | 'webdav_disconnect'
  | 'webdav_sync_now'
  | 's3_status'
  | 's3_connect'
  | 's3_disconnect'
  | 's3_sync_now'
  | 'syncthing_get_bundle_info'
  | 'syncthing_pick_bundle_dir'
  | 'syncthing_export_bundle'
  | 'syncthing_import_bundle'
  | 'syncthing_sync_progress'
  | 'open_in_external_viewer'
  | 'save_book_quote';

interface TauriInternals {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  transformCallback?: (callback: (payload: unknown) => void, once?: boolean) => number;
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

/** Inscreve-se em um evento Tauri v2 (`app.emit`) sem depender de `@tauri-apps/api`. */
export async function listenEvent<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<() => void> {
  const internals = typeof window !== 'undefined' ? window.__TAURI_INTERNALS__ : undefined;
  if (!internals?.invoke || !internals.transformCallback) {
    return () => {};
  }
  const cbId = internals.transformCallback((raw) => {
    const evt = raw as { payload?: T };
    if (evt && 'payload' in evt && evt.payload !== undefined) {
      handler(evt.payload);
    }
  });
  const eventId = await internals.invoke<number>('plugin:event|listen', {
    event,
    target: { kind: 'Any' },
    handler: cbId,
  });
  return () => {
    void internals.invoke('plugin:event|unlisten', { event, eventId }).catch(() => {});
  };
}
