import { BookOpen, ExternalLink, FolderInput, Pencil, RotateCcw, Sparkles, Star, Trash2 } from 'lucide-react';
import { useEffect, useRef } from 'react';
import type { FolderItem, LibraryDocument } from '../lib/cerneApi';

interface ContextMenuProps {
  x: number;
  y: number;
  document: LibraryDocument;
  folders: FolderItem[];
  onClose: () => void;
  onOpen: (id: string) => void;
  onToggleFavorite: (id: string) => void;
  onRename: (id: string) => void;
  onMove: (docId: string, folderId: string) => void;
  onDelete: (id: string) => void;
  onRestore?: (id: string) => void;
  onSanitizeBook?: (doc: LibraryDocument) => void;
  onOpenExternal?: (doc: LibraryDocument) => void;
}

export function ContextMenu({
  x,
  y,
  document,
  folders,
  onClose,
  onOpen,
  onToggleFavorite,
  onRename,
  onMove,
  onDelete,
  onRestore,
  onSanitizeBook,
  onOpenExternal,
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [onClose]);

  const targetFolders = folders.filter(
    (f) => f.zone === document.zone && f.id !== document.folder,
  );

  const clampedX = Math.min(x, window.innerWidth - 220);
  const clampedY = Math.min(y, window.innerHeight - 260);

  const itemCls =
    'flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-ink-primary transition hover:bg-surface-hover';

  return (
    <div
      ref={menuRef}
      style={{ left: Math.max(8, clampedX), top: Math.max(8, clampedY) }}
      className="fixed z-50 w-52 rounded-xl border border-surface-border bg-surface-card p-1.5 shadow-2xl"
    >
      {document.deletedAt ? (
        <>
          {onRestore && (
            <button
              className={itemCls}
              onClick={() => {
                onRestore(document.id);
                onClose();
              }}
            >
              <RotateCcw className="h-3.5 w-3.5 text-accent" />
              Restaurar item
            </button>
          )}
          <div className="my-1 border-t border-surface-border" />
          <button
            className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-warn transition hover:bg-warn-soft"
            onClick={() => {
              if (window.confirm(`Excluir "${document.title}" permanentemente?`)) {
                onDelete(document.id);
              }
              onClose();
            }}
          >
            <Trash2 className="h-3.5 w-3.5" />
            Excluir permanentemente
          </button>
        </>
      ) : (
        <>
          <button
            className={itemCls}
            onClick={() => {
              onOpen(document.id);
              onClose();
            }}
          >
            <BookOpen className="h-3.5 w-3.5 text-ink-muted" />
            Abrir detalhes
          </button>
          <button
            className={itemCls}
            onClick={() => {
              onToggleFavorite(document.id);
              onClose();
            }}
          >
            <Star
              className={`h-3.5 w-3.5 ${document.favorite ? 'fill-vault text-vault' : 'text-ink-muted'}`}
            />
            {document.favorite ? 'Remover favorito' : 'Favoritar'}
          </button>
          <button
            className={itemCls}
            onClick={() => {
              onRename(document.id);
              onClose();
            }}
          >
            <Pencil className="h-3.5 w-3.5 text-ink-muted" />
            Renomear
          </button>
          {onSanitizeBook && document.zone === 'public' && (document.format === 'EPUB' || document.format === 'PDF') && (
            <button
              className={itemCls}
              onClick={() => {
                onSanitizeBook(document);
                onClose();
              }}
            >
              <Sparkles className="h-3.5 w-3.5 text-accent" />
              Sanitizar (capa + nome)
            </button>
          )}
          {onOpenExternal && document.zone === 'public' && (
            <button
              className={itemCls}
              onClick={() => {
                onOpenExternal(document);
                onClose();
              }}
            >
              <ExternalLink className="h-3.5 w-3.5 text-ink-muted" />
              Abrir em visualizador externo
            </button>
          )}

          {targetFolders.length > 0 && (
            <>
              <div className="my-1 border-t border-surface-border" />
              <div className="flex items-center gap-1.5 px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider text-ink-muted">
                <FolderInput className="h-3 w-3" />
                Mover para
              </div>
              <div className="max-h-40 overflow-y-auto">
                {targetFolders.map((folder) => (
                  <button
                    key={folder.id}
                    className="flex w-full items-center truncate rounded-lg px-3 py-1 text-left text-xs text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
                    onClick={() => {
                      onMove(document.id, folder.id);
                      onClose();
                    }}
                  >
                    {folder.name}
                  </button>
                ))}
              </div>
            </>
          )}

          <div className="my-1 border-t border-surface-border" />
          <button
            className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-warn transition hover:bg-warn-soft"
            onClick={() => {
              onDelete(document.id);
              onClose();
            }}
          >
            <Trash2 className="h-3.5 w-3.5" />
            Mover para Lixeira
          </button>
        </>
      )}
    </div>
  );
}
