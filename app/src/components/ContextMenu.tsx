import { BookOpen, ExternalLink, FolderInput, Info, Pencil, RotateCcw, Sparkles, Star, Trash2, X } from 'lucide-react';
import { useEffect, useRef } from 'react';
import type { FolderItem, LibraryDocument } from '../lib/cerneApi';
import { confirmAction } from './ConfirmDialog';

interface ContextMenuProps {
  x: number;
  y: number;
  document: LibraryDocument;
  folders: FolderItem[];
  onClose: () => void;
  onOpen: (id: string) => void;
  onOpenReader?: (id: string) => void;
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
  onOpenReader,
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

  const isMobileViewport = typeof window !== 'undefined' && window.innerWidth < 640;
  const clampedX = Math.min(x, window.innerWidth - 224);
  const clampedY = Math.min(y, window.innerHeight - 300);

  const itemCls =
    'flex w-full min-h-[44px] sm:min-h-0 items-center gap-2.5 sm:gap-2 rounded-lg px-3 py-2.5 sm:px-2.5 sm:py-1.5 text-left text-sm sm:text-xs text-ink-primary transition hover:bg-surface-hover';

  return (
    <>
      {isMobileViewport && (
        <div
          className="cerne-fade-in fixed inset-0 z-40 bg-black/50 sm:hidden"
          onClick={onClose}
        />
      )}
      <div
        ref={menuRef}
        role="menu"
        style={
          isMobileViewport
            ? { paddingBottom: 'max(0.75rem, env(safe-area-inset-bottom))' }
            : { left: Math.max(8, clampedX), top: Math.max(8, clampedY) }
        }
        className={
          isMobileViewport
            ? 'cerne-fade-in fixed inset-x-0 bottom-0 z-50 max-h-[80dvh] overflow-y-auto rounded-t-2xl border-t border-surface-border bg-surface-card p-3 shadow-2xl'
            : 'fixed z-50 w-56 rounded-xl border border-surface-border bg-surface-card p-1.5 shadow-2xl'
        }
      >
        {isMobileViewport && (
          <div className="mb-2 flex items-center justify-between gap-2 border-b border-surface-border pb-2.5">
            <span className="truncate text-xs font-semibold text-ink-primary">
              {document.title}
            </span>
            <button
              type="button"
              onClick={onClose}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Fechar menu"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        )}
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
              <RotateCcw className="h-4 w-4 text-accent sm:h-3.5 sm:w-3.5" />
              Restaurar item
            </button>
          )}
          <div className="my-1 border-t border-surface-border" />
          <button
            className="flex min-h-[44px] w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left text-sm text-warn transition hover:bg-warn-soft sm:min-h-0 sm:gap-2 sm:px-2.5 sm:py-1.5 sm:text-xs"
            onClick={() => {
              onClose();
              void confirmAction({
                title: 'Excluir permanentemente',
                message: `Excluir "${document.title}" permanentemente? Esta ação não pode ser desfeita.`,
                confirmLabel: 'Excluir',
                destructive: true,
              }).then((ok) => {
                if (ok) onDelete(document.id);
              });
            }}
          >
            <Trash2 className="h-4 w-4 sm:h-3.5 sm:w-3.5" />
            Excluir permanentemente
          </button>
        </>
      ) : (
        <>
          {onOpenReader && (
            <button
              className={`${itemCls} font-medium text-accent`}
              onClick={() => {
                onOpenReader(document.id);
                onClose();
              }}
            >
              <BookOpen className="h-4 w-4 text-accent sm:h-3.5 sm:w-3.5" />
              Abrir no leitor
            </button>
          )}
          <button
            className={itemCls}
            onClick={() => {
              onOpen(document.id);
              onClose();
            }}
          >
            <Info className="h-4 w-4 text-ink-muted sm:h-3.5 sm:w-3.5" />
            Ver detalhes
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
              <div className="max-h-44 overflow-y-auto">
                {targetFolders.map((folder) => (
                  <button
                    key={folder.id}
                    className="flex min-h-[44px] w-full items-center truncate rounded-lg px-3 py-2.5 text-left text-sm text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary sm:min-h-0 sm:py-1.5 sm:text-xs"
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
            className="flex min-h-[44px] w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left text-sm text-warn transition hover:bg-warn-soft sm:min-h-0 sm:gap-2 sm:px-2.5 sm:py-1.5 sm:text-xs"
            onClick={() => {
              onDelete(document.id);
              onClose();
            }}
          >
            <Trash2 className="h-4 w-4 sm:h-3.5 sm:w-3.5" />
            Mover para Lixeira
          </button>
        </>
      )}
      </div>
    </>
  );
}
