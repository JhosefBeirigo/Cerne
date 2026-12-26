import {
  AlertTriangle,
  BookOpen,
  Check,
  Clock,
  CloudOff,
  FileType,
  Folder,
  FolderPlus,
  Lock,
  Palette,
  Pencil,
  RefreshCw,
  ShieldCheck,
  Star,
  Trash2,
  Unlock,
  X,
} from 'lucide-react';
import { useState } from 'react';
import {
  ALL_FORMATS,
  THEMES,
  type DocFormat,
  type FolderItem,
  type LibraryDocument,
  type SyncState,
  type ThemeId,
} from '../lib/cerneApi';

export type NavFilter =
  | { kind: 'all' }
  | { kind: 'recent' }
  | { kind: 'favorites' }
  | { kind: 'conflicts' }
  | { kind: 'format'; format: DocFormat }
  | { kind: 'folder'; folderId: string };

interface SidebarProps {
  folders: FolderItem[];
  documents: LibraryDocument[];
  activeFilter: NavFilter;
  onSelectFilter: (filter: NavFilter) => void;
  vaultUnlocked: boolean;
  onOpenVaultModal: () => void;
  onLockVault: () => void;
  onCreateFolder: (zone: 'public' | 'vault') => void;
  onRenameFolder: (id: string, name: string) => void;
  onDeleteFolder: (id: string) => void;
  syncState: SyncState;
  onToggleSync: () => void;
  theme: ThemeId;
  onChangeTheme: (theme: ThemeId) => void;
}

export function Sidebar({
  folders,
  documents,
  activeFilter,
  onSelectFilter,
  vaultUnlocked,
  onOpenVaultModal,
  onLockVault,
  onCreateFolder,
  onRenameFolder,
  onDeleteFolder,
  syncState,
  onToggleSync,
  theme,
  onChangeTheme,
}: SidebarProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState('');
  const [themeOpen, setThemeOpen] = useState(false);

  const publicDocs = documents.filter((d) => d.zone === 'public');
  const publicFolders = folders.filter((f) => f.zone === 'public');
  const vaultFolders = folders.filter((f) => f.zone === 'vault');
  const conflictCount = publicDocs.filter((d) => d.conflict).length;

  const isSelected = (candidate: NavFilter) => {
    if (candidate.kind !== activeFilter.kind) return false;
    if (candidate.kind === 'folder' && activeFilter.kind === 'folder') {
      return candidate.folderId === activeFilter.folderId;
    }
    if (candidate.kind === 'format' && activeFilter.kind === 'format') {
      return candidate.format === activeFilter.format;
    }
    return true;
  };

  const navBtn = (active: boolean) =>
    `flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-sm transition ${
      active
        ? 'bg-accent-soft font-medium text-accent'
        : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
    }`;

  const commitRename = (id: string) => {
    const trimmed = editingName.trim();
    if (trimmed) onRenameFolder(id, trimmed);
    setEditingId(null);
  };

  const renderFolderRow = (folder: FolderItem, isVault: boolean) => {
    const count = documents.filter((d) => d.folder === folder.id).length;
    if (editingId === folder.id) {
      return (
        <div key={folder.id} className="flex items-center gap-1 px-1 py-0.5">
          <input
            autoFocus
            value={editingName}
            onChange={(e) => setEditingName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') commitRename(folder.id);
              if (e.key === 'Escape') setEditingId(null);
            }}
            className="min-w-0 flex-1 rounded border border-accent bg-surface-bg px-2 py-1 text-xs text-ink-primary outline-none"
          />
          <button
            onClick={() => commitRename(folder.id)}
            className="rounded p-1 text-accent hover:bg-accent-soft"
            title="Salvar"
          >
            <Check className="h-3 w-3" />
          </button>
          <button
            onClick={() => setEditingId(null)}
            className="rounded p-1 text-ink-muted hover:bg-surface-hover"
            title="Cancelar"
          >
            <X className="h-3 w-3" />
          </button>
        </div>
      );
    }

    return (
      <div key={folder.id} className="group flex items-center gap-0.5">
        <button
          className={`${navBtn(isSelected({ kind: 'folder', folderId: folder.id }))} min-w-0 flex-1`}
          onClick={() => onSelectFilter({ kind: 'folder', folderId: folder.id })}
        >
          <span className="flex min-w-0 items-center gap-2">
            <Folder className={`h-4 w-4 shrink-0 ${isVault ? 'text-vault' : ''}`} />
            <span className={`truncate ${isVault ? 'text-xs' : ''}`}>{folder.name}</span>
          </span>
          <span className="text-[11px] text-ink-muted group-hover:hidden">{count}</span>
        </button>
        <div className="hidden shrink-0 items-center group-hover:flex">
          <button
            onClick={() => {
              setEditingId(folder.id);
              setEditingName(folder.name);
            }}
            className="rounded p-1 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
            title="Renomear pasta"
          >
            <Pencil className="h-3 w-3" />
          </button>
          <button
            onClick={() => {
              if (window.confirm(`Excluir a pasta "${folder.name}"?`)) {
                onDeleteFolder(folder.id);
              }
            }}
            className="rounded p-1 text-ink-muted hover:bg-warn-soft hover:text-warn"
            title="Excluir pasta"
          >
            <Trash2 className="h-3 w-3" />
          </button>
        </div>
      </div>
    );
  };

  return (
    <aside className="flex h-full w-64 shrink-0 flex-col border-r border-surface-border bg-surface-panel">
      {/* Brand */}
      <div className="flex items-center gap-2.5 border-b border-surface-border px-4 py-3.5">
        <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-accent font-semibold text-accent-ink">
          C
        </div>
        <div className="min-w-0">
          <div className="text-sm font-semibold tracking-tight text-ink-primary">Cerne</div>
          <div className="text-[11px] text-ink-muted">Offline-first · BYOC</div>
        </div>
      </div>

      {/* Navigation */}
      <div className="flex-1 space-y-5 overflow-y-auto px-3 py-3">
        {/* Cofre E2EE no topo */}
        <section className="space-y-1.5 rounded-xl border border-vault/30 bg-surface-card p-2.5">
          <div className="flex items-center justify-between px-1">
            <span className="flex items-center gap-1.5 text-xs font-semibold text-vault">
              <ShieldCheck className="h-3.5 w-3.5" />
              Cofre E2EE
            </span>
            <span
              className={`rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                vaultUnlocked ? 'bg-accent-soft text-accent' : 'bg-vault-soft text-vault'
              }`}
            >
              {vaultUnlocked ? 'Aberto' : 'Trancado'}
            </span>
          </div>

          {vaultUnlocked ? (
            <>
              <div className="space-y-0.5 pt-0.5">
                {vaultFolders.map((folder) => renderFolderRow(folder, true))}
              </div>
              <div className="flex gap-1.5">
                <button
                  onClick={() => onCreateFolder('vault')}
                  className="flex flex-1 items-center justify-center gap-1 rounded-lg border border-surface-border px-2 py-1 text-[11px] font-medium text-ink-secondary transition hover:bg-surface-hover"
                >
                  <FolderPlus className="h-3 w-3" />
                  Pasta
                </button>
                <button
                  onClick={onLockVault}
                  className="flex flex-1 items-center justify-center gap-1 rounded-lg border border-surface-border px-2 py-1 text-[11px] font-medium text-ink-secondary transition hover:bg-surface-hover"
                >
                  <Lock className="h-3 w-3" />
                  Trancar
                </button>
              </div>
            </>
          ) : (
            <button
              onClick={onOpenVaultModal}
              className="flex w-full items-center justify-center gap-1.5 rounded-lg bg-vault-soft px-2.5 py-1.5 text-xs font-medium text-vault transition hover:opacity-90"
            >
              <Unlock className="h-3.5 w-3.5" />
              Destrancar Cofre
            </button>
          )}
        </section>

        {/* Biblioteca Pública */}
        <section className="space-y-0.5">
          <div className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
            Biblioteca Pública
          </div>
          <button
            className={navBtn(isSelected({ kind: 'all' }))}
            onClick={() => onSelectFilter({ kind: 'all' })}
          >
            <span className="flex items-center gap-2">
              <BookOpen className="h-4 w-4" />
              Todos os itens
            </span>
            <span className="text-xs text-ink-muted">{publicDocs.length}</span>
          </button>
          <button
            className={navBtn(isSelected({ kind: 'recent' }))}
            onClick={() => onSelectFilter({ kind: 'recent' })}
          >
            <span className="flex items-center gap-2">
              <Clock className="h-4 w-4" />
              Recentes
            </span>
          </button>
          <button
            className={navBtn(isSelected({ kind: 'favorites' }))}
            onClick={() => onSelectFilter({ kind: 'favorites' })}
          >
            <span className="flex items-center gap-2">
              <Star className="h-4 w-4" />
              Favoritos
            </span>
          </button>
          <button
            className={navBtn(isSelected({ kind: 'conflicts' }))}
            onClick={() => onSelectFilter({ kind: 'conflicts' })}
          >
            <span className="flex items-center gap-2">
              <AlertTriangle className="h-4 w-4" />
              Conflitos
            </span>
            {conflictCount > 0 && (
              <span className="rounded-full bg-warn-soft px-1.5 py-0.5 text-[11px] font-medium text-warn">
                {conflictCount}
              </span>
            )}
          </button>
        </section>

        {/* Tipos de arquivo */}
        <section className="space-y-0.5">
          <div className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
            Tipos
          </div>
          {ALL_FORMATS.map((fmt) => {
            const count = documents.filter(
              (d) => d.format === fmt && (d.zone === 'public' || vaultUnlocked),
            ).length;
            return (
              <button
                key={fmt}
                className={navBtn(isSelected({ kind: 'format', format: fmt }))}
                onClick={() => onSelectFilter({ kind: 'format', format: fmt })}
              >
                <span className="flex items-center gap-2">
                  <FileType className="h-3.5 w-3.5" />
                  {fmt}
                </span>
                <span className="text-xs text-ink-muted">{count}</span>
              </button>
            );
          })}
        </section>

        {/* Pastas */}
        <section className="space-y-0.5">
          <div className="flex items-center justify-between px-2.5 pb-1">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
              Pastas
            </span>
            <button
              onClick={() => onCreateFolder('public')}
              className="rounded p-0.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              title="Nova pasta"
            >
              <FolderPlus className="h-3.5 w-3.5" />
            </button>
          </div>
          {publicFolders.map((folder) => renderFolderRow(folder, false))}
        </section>
      </div>

      {/* Theme picker + Sync status footer */}
      <div className="relative border-t border-surface-border px-3 py-2.5">
        {themeOpen && (
          <div className="absolute bottom-12 left-3 right-3 z-30 rounded-xl border border-surface-border bg-surface-card p-1.5 shadow-xl">
            <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-ink-muted">
              Tema do aplicativo
            </div>
            <div className="grid grid-cols-1 gap-0.5">
              {THEMES.map((t) => (
                <button
                  key={t.id}
                  onClick={() => {
                    onChangeTheme(t.id);
                    setThemeOpen(false);
                  }}
                  className={`flex items-center justify-between rounded-lg px-2 py-1.5 text-xs transition ${
                    theme === t.id
                      ? 'bg-accent-soft font-medium text-accent'
                      : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                  }`}
                >
                  <span className="flex items-center gap-2">
                    <span
                      className="h-3 w-3 rounded-full border border-black/15"
                      style={{ backgroundColor: t.swatch }}
                    />
                    {t.label}
                  </span>
                  {theme === t.id && <Check className="h-3.5 w-3.5" />}
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="flex items-center justify-between">
          <button
            onClick={onToggleSync}
            className="flex items-center gap-1.5 rounded-md px-2 py-1 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
            title="Sincronização (documentos + páginas de leitura entre dispositivos)"
          >
            {syncState === 'offline' ? (
              <>
                <CloudOff className="h-3.5 w-3.5 text-ink-muted" />
                Offline
              </>
            ) : (
              <>
                <RefreshCw
                  className={`h-3.5 w-3.5 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`}
                />
                {syncState === 'syncing' ? 'Sincronizando...' : 'Drive em dia'}
              </>
            )}
          </button>

          <button
            onClick={() => setThemeOpen((o) => !o)}
            className="flex items-center gap-1 rounded-md px-2 py-1 text-xs text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
            title="Escolher tema"
          >
            <Palette className="h-3.5 w-3.5" />
            Tema
          </button>
        </div>
      </div>
    </aside>
  );
}
