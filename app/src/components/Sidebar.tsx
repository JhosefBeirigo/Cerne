import {
  AlertTriangle,
  BookOpen,
  Clock,
  CloudOff,
  Folder,
  Lock,
  Moon,
  RefreshCw,
  ShieldCheck,
  Star,
  Sun,
  Unlock,
} from 'lucide-react';
import type { FolderItem, SyncState } from '../lib/cerneApi';

export type NavFilter =
  | { kind: 'all' }
  | { kind: 'recent' }
  | { kind: 'favorites' }
  | { kind: 'conflicts' }
  | { kind: 'folder'; folderId: string };

interface SidebarProps {
  folders: FolderItem[];
  activeFilter: NavFilter;
  onSelectFilter: (filter: NavFilter) => void;
  vaultUnlocked: boolean;
  onOpenVaultModal: () => void;
  onLockVault: () => void;
  conflictCount: number;
  totalPublicCount: number;
  syncState: SyncState;
  onToggleSync: () => void;
  darkMode: boolean;
  onToggleDark: () => void;
}

export function Sidebar({
  folders,
  activeFilter,
  onSelectFilter,
  vaultUnlocked,
  onOpenVaultModal,
  onLockVault,
  conflictCount,
  totalPublicCount,
  syncState,
  onToggleSync,
  darkMode,
  onToggleDark,
}: SidebarProps) {
  const publicFolders = folders.filter((f) => f.zone === 'public');
  const vaultFolders = folders.filter((f) => f.zone === 'vault');

  const isSelected = (candidate: NavFilter) => {
    if (candidate.kind !== activeFilter.kind) return false;
    if (candidate.kind === 'folder' && activeFilter.kind === 'folder') {
      return candidate.folderId === activeFilter.folderId;
    }
    return true;
  };

  const navBtn = (active: boolean) =>
    `flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-sm transition ${
      active
        ? 'bg-accent-soft font-medium text-accent'
        : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
    }`;

  return (
    <aside className="flex h-full w-64 shrink-0 flex-col border-r border-surface-border bg-surface-panel">
      {/* Brand */}
      <div className="flex items-center gap-2.5 border-b border-surface-border px-4 py-4">
        <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-accent text-accent-ink font-semibold">
          C
        </div>
        <div className="min-w-0">
          <div className="text-sm font-semibold tracking-tight text-ink-primary">Cerne</div>
          <div className="text-[11px] text-ink-muted">Offline-first · BYOC</div>
        </div>
      </div>

      {/* Navigation */}
      <div className="flex-1 overflow-y-auto px-3 py-3 space-y-5">
        <section className="space-y-0.5">
          <div className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
            Biblioteca Pública
          </div>
          <button className={navBtn(isSelected({ kind: 'all' }))} onClick={() => onSelectFilter({ kind: 'all' })}>
            <span className="flex items-center gap-2">
              <BookOpen className="h-4 w-4" />
              Todos os itens
            </span>
            <span className="text-xs text-ink-muted">{totalPublicCount}</span>
          </button>
          <button className={navBtn(isSelected({ kind: 'recent' }))} onClick={() => onSelectFilter({ kind: 'recent' })}>
            <span className="flex items-center gap-2">
              <Clock className="h-4 w-4" />
              Recentes
            </span>
          </button>
          <button className={navBtn(isSelected({ kind: 'favorites' }))} onClick={() => onSelectFilter({ kind: 'favorites' })}>
            <span className="flex items-center gap-2">
              <Star className="h-4 w-4" />
              Favoritos
            </span>
          </button>
          <button className={navBtn(isSelected({ kind: 'conflicts' }))} onClick={() => onSelectFilter({ kind: 'conflicts' })}>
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

        <section className="space-y-0.5">
          <div className="px-2.5 pb-1 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
            Pastas
          </div>
          {publicFolders.map((folder) => (
            <button
              key={folder.id}
              className={navBtn(isSelected({ kind: 'folder', folderId: folder.id }))}
              onClick={() => onSelectFilter({ kind: 'folder', folderId: folder.id })}
            >
              <span className="flex items-center gap-2 truncate">
                <Folder className="h-4 w-4 shrink-0" />
                <span className="truncate">{folder.name}</span>
              </span>
              <span className="text-xs text-ink-muted">{folder.count}</span>
            </button>
          ))}
        </section>

        {/* Cofre E2EE */}
        <section className="space-y-1.5 rounded-xl border border-surface-border bg-surface-card p-2.5">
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
                {vaultFolders.map((folder) => (
                  <button
                    key={folder.id}
                    className={navBtn(isSelected({ kind: 'folder', folderId: folder.id }))}
                    onClick={() => onSelectFilter({ kind: 'folder', folderId: folder.id })}
                  >
                    <span className="flex items-center gap-2 truncate">
                      <Folder className="h-3.5 w-3.5 shrink-0 text-vault" />
                      <span className="truncate text-xs">{folder.name}</span>
                    </span>
                    <span className="text-[11px] text-ink-muted">{folder.count}</span>
                  </button>
                ))}
              </div>
              <button
                onClick={onLockVault}
                className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-surface-border px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              >
                <Lock className="h-3.5 w-3.5" />
                Trancar Cofre
              </button>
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
      </div>

      {/* Footer status */}
      <div className="flex items-center justify-between border-t border-surface-border px-3 py-2.5">
        <button
          onClick={onToggleSync}
          className="flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
          title="Alternar simulação de sincronização"
        >
          {syncState === 'offline' ? (
            <>
              <CloudOff className="h-3.5 w-3.5 text-ink-muted" />
              Offline
            </>
          ) : (
            <>
              <RefreshCw className={`h-3.5 w-3.5 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`} />
              {syncState === 'syncing' ? 'Sincronizando...' : 'Drive em dia'}
            </>
          )}
        </button>

        <button
          onClick={onToggleDark}
          className="rounded-md p-1.5 text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
          aria-label="Alternar tema"
        >
          {darkMode ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
        </button>
      </div>
    </aside>
  );
}
