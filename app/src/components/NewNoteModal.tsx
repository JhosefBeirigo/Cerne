import { FilePlus2, X } from 'lucide-react';
import { useEffect, useState, type FormEvent } from 'react';
import type { FolderItem, Zone } from '../lib/cerneApi';

interface NewNoteModalProps {
  open: boolean;
  folders: FolderItem[];
  vaultUnlocked: boolean;
  defaultFolderId: string;
  onClose: () => void;
  onCreate: (payload: {
    title: string;
    content: string;
    folderId: string;
    zone: Zone;
  }) => Promise<boolean> | boolean;
}

export function NewNoteModal({
  open,
  folders,
  vaultUnlocked,
  defaultFolderId,
  onClose,
  onCreate,
}: NewNoteModalProps) {
  const [title, setTitle] = useState('');
  const [content, setContent] = useState('');
  const [folderId, setFolderId] = useState(defaultFolderId);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setFolderId(defaultFolderId);
    } else {
      setTitle('');
      setContent('');
    }
  }, [open, defaultFolderId]);

  if (!open) return null;

  const availableFolders = folders.filter((f) => f.zone === 'public' || vaultUnlocked);
  const effectiveFolderId = availableFolders.some((f) => f.id === folderId)
    ? folderId
    : (availableFolders[0]?.id ?? 'notas');
  const selectedFolder = availableFolders.find((f) => f.id === effectiveFolderId);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const cleanTitle = title.trim();
    if (!cleanTitle || submitting) return;
    setSubmitting(true);
    try {
      const ok = await onCreate({
        title: cleanTitle,
        content,
        folderId: effectiveFolderId,
        zone: selectedFolder?.zone ?? 'public',
      });
      if (ok) {
        setTitle('');
        setContent('');
        onClose();
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm">
      <div className="w-full max-w-lg rounded-2xl border border-surface-border bg-surface-card p-6 shadow-2xl">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2.5">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-accent-soft text-accent">
              <FilePlus2 className="h-4 w-4" />
            </div>
            <h2 className="text-base font-semibold text-ink-primary">Nova nota (.md)</h2>
          </div>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
            aria-label="Fechar"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="mt-4 space-y-3">
          <div>
            <label className="mb-1 block text-xs font-medium text-ink-secondary">Título</label>
            <input
              autoFocus
              required
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="Ex.: Anotações do capítulo 3"
              className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-sm text-ink-primary outline-none focus:border-accent"
            />
          </div>

          <div>
            <label className="mb-1 block text-xs font-medium text-ink-secondary">Pasta</label>
            <select
              value={effectiveFolderId}
              onChange={(e) => setFolderId(e.target.value)}
              className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-sm text-ink-primary outline-none focus:border-accent"
            >
              {availableFolders.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.zone === 'vault' ? `[Cofre] ${f.name}` : f.name}
                </option>
              ))}
            </select>
          </div>

          <div>
            <label className="mb-1 block text-xs font-medium text-ink-secondary">Conteúdo</label>
            <textarea
              rows={5}
              value={content}
              onChange={(e) => setContent(e.target.value)}
              placeholder="Escreva em Markdown ou texto simples..."
              className="w-full resize-none rounded-lg border border-surface-border bg-surface-bg px-3 py-2 font-mono text-xs text-ink-primary outline-none focus:border-accent"
            />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-surface-border px-3.5 py-2 text-xs font-medium text-ink-secondary hover:bg-surface-hover"
            >
              Cancelar
            </button>
            <button
              type="submit"
              className="rounded-lg bg-accent px-4 py-2 text-xs font-semibold text-accent-ink hover:opacity-90"
            >
              Criar nota
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
