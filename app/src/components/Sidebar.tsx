import {
  AlertTriangle,
  BookOpen,
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  CloudOff,
  Folder,
  FolderOpen,
  FolderPlus,
  HelpCircle,
  Lock,
  Palette,
  Pencil,
  RefreshCw,
  Settings,
  Star,
  Trash2,
  Unlock,
  X,
} from 'lucide-react';
import { memo, useState } from 'react';
import cerneIcon from '../assets/cerne-icon.png';
import {
  THEMES,
  type DocFormat,
  type FolderItem,
  type LibraryDocument,
  type SyncState,
  type ThemeId,
} from '../lib/cerneApi';
import {
  classifyDocIntoChild,
  getStackGroups,
  type StackPresetId,
} from '../lib/sidebarStacks';
import { confirmAction } from './ConfirmDialog';

export type NavFilter =
  | { kind: 'all' }
  | { kind: 'recent' }
  | { kind: 'favorites' }
  | { kind: 'conflicts' }
  | { kind: 'trash' }
  | { kind: 'folders' }
  | { kind: 'format'; format: DocFormat }
  | { kind: 'stack'; groupId: string; childId?: string }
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
  onDropDocumentOnFolder: (docId: string, folderId: string) => void;
  syncState: SyncState;
  onToggleSync: () => void;
  theme: ThemeId;
  onChangeTheme: (theme: ThemeId) => void;
  onOpenSettings: () => void;
  onOpenHelp: () => void;
  stacksPreset: StackPresetId;
  mobileOpen?: boolean;
  onCloseMobile?: () => void;
  desktopCollapsed?: boolean;
}

interface FolderTreeNode {
  key: string;
  label: string;
  folder?: FolderItem;
  children: FolderTreeNode[];
  directCount: number;
  totalCount: number;
}

function buildFolderTree(
  zoneFolders: FolderItem[],
  documents: LibraryDocument[],
): FolderTreeNode[] {
  const roots: FolderTreeNode[] = [];
  const nodeMap = new Map<string, FolderTreeNode>();

  const sorted = [...zoneFolders].sort((a, b) =>
    a.name.localeCompare(b.name, 'pt-BR', { sensitivity: 'base' }),
  );

  for (const folder of sorted) {
    const directCount = documents.filter((d) => d.folder === folder.id && !d.deletedAt).length;
    const parts = folder.name
      .split('/')
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
    const segments = parts.length > 0 ? parts : [folder.name];

    let parentList = roots;
    let pathKey = '';
    for (let i = 0; i < segments.length; i++) {
      const seg = segments[i];
      pathKey = pathKey ? `${pathKey}/${seg}` : seg;
      const normKey = pathKey.toLowerCase();
      let node = nodeMap.get(normKey);
      if (!node) {
        node = {
          key: normKey,
          label: seg,
          children: [],
          directCount: 0,
          totalCount: 0,
        };
        nodeMap.set(normKey, node);
        parentList.push(node);
      }
      if (i === segments.length - 1) {
        node.folder = folder;
        node.directCount += directCount;
      }
      parentList = node.children;
    }
  }

  const computeTotals = (nodes: FolderTreeNode[]): number => {
    let sum = 0;
    for (const n of nodes) {
      const childSum = computeTotals(n.children);
      n.totalCount = n.directCount + childSum;
      sum += n.totalCount;
    }
    return sum;
  };
  computeTotals(roots);
  return roots;
}

export const Sidebar = memo(function Sidebar({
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
  onDropDocumentOnFolder,
  syncState,
  onToggleSync,
  theme,
  onChangeTheme,
  onOpenSettings,
  onOpenHelp,
  stacksPreset,
  mobileOpen = false,
  onCloseMobile,
  desktopCollapsed = false,
}: SidebarProps) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState('');
  const [themeOpen, setThemeOpen] = useState(false);
  const [dragOverFolderId, setDragOverFolderId] = useState<string | null>(null);
  const [expandedKeys, setExpandedKeys] = useState<Record<string, boolean>>({});
  const [stacksSectionOpen, setStacksSectionOpen] = useState(true);

  const toggleNode = (key: string) => {
    setExpandedKeys((prev) => ({ ...prev, [key]: !(prev[key] ?? true) }));
  };

  const publicDocs = documents.filter((d) => d.zone === 'public' && !d.deletedAt);
  const trashedCount = documents.filter(
    (d) => d.deletedAt && (d.zone === 'public' || vaultUnlocked),
  ).length;
  const publicFolders = folders.filter((f) => f.zone === 'public');
  const vaultFolders = folders.filter((f) => f.zone === 'vault');
  const conflictCount = publicDocs.filter((d) => d.conflict).length;

  const isSelected = (candidate: NavFilter) => {
    if (candidate.kind !== activeFilter.kind) return false;
    if (candidate.kind === 'folder' && activeFilter.kind === 'folder') {
      return candidate.folderId === activeFilter.folderId;
    }
    return true;
  };

  const navBtn = (active: boolean) =>
    `flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-[13px] transition ${
      active
        ? 'bg-accent-soft font-medium text-accent'
        : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
    }`;

  const commitRename = (id: string) => {
    const trimmed = editingName.trim();
    if (trimmed) onRenameFolder(id, trimmed);
    setEditingId(null);
  };

  const renderFolderTree = (nodes: FolderTreeNode[], isVault: boolean, depth = 0) => {
    return nodes.map((node) => {
      const hasChildren = node.children.length > 0;
      const isExpanded = expandedKeys[node.key] ?? true;
      const folder = node.folder;
      const isSelectedNode =
        folder !== undefined && isSelected({ kind: 'folder', folderId: folder.id });

      if (folder && editingId === folder.id) {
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
            >
              <Check className="h-3 w-3" />
            </button>
            <button
              onClick={() => setEditingId(null)}
              className="rounded p-1 text-ink-muted hover:bg-surface-hover"
            >
              <X className="h-3 w-3" />
            </button>
          </div>
        );
      }

      const isDragOver = folder !== undefined && dragOverFolderId === folder.id;
      const rowKey = folder?.id ?? `group-${node.key}`;

      return (
        <div key={rowKey}>
          <div
            onDragOver={(e) => {
              if (folder && e.dataTransfer.types.includes('application/x-cerne-doc')) {
                e.preventDefault();
                setDragOverFolderId(folder.id);
              }
            }}
            onDragLeave={() => {
              if (folder && dragOverFolderId === folder.id) setDragOverFolderId(null);
            }}
            onDrop={(e) => {
              if (!folder) return;
              const docId = e.dataTransfer.getData('application/x-cerne-doc');
              setDragOverFolderId(null);
              if (docId) {
                e.preventDefault();
                onDropDocumentOnFolder(docId, folder.id);
              }
            }}
            className={`group flex items-center gap-0.5 rounded-lg transition ${
              isDragOver ? 'bg-accent-soft/50 ring-2 ring-accent' : ''
            }`}
          >
            {hasChildren ? (
              <button
                onClick={() => toggleNode(node.key)}
                className="shrink-0 rounded p-0.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
                aria-label={isExpanded ? 'Recolher subpastas' : 'Expandir subpastas'}
              >
                {isExpanded ? (
                  <ChevronDown className="h-3 w-3" />
                ) : (
                  <ChevronRight className="h-3 w-3" />
                )}
              </button>
            ) : (
              <span className="w-4 shrink-0" />
            )}

            <button
              className={`${navBtn(isSelectedNode)} min-w-0 flex-1 px-1.5`}
              onClick={() => {
                if (folder) {
                  onSelectFilter({ kind: 'folder', folderId: folder.id });
                } else if (hasChildren) {
                  toggleNode(node.key);
                }
              }}
            >
              <span className="flex min-w-0 items-center gap-1.5">
                {isExpanded && hasChildren ? (
                  <FolderOpen
                    className={`h-3.5 w-3.5 shrink-0 ${isVault ? 'text-vault' : 'opacity-80'}`}
                  />
                ) : (
                  <Folder
                    className={`h-3.5 w-3.5 shrink-0 ${isVault ? 'text-vault' : 'opacity-70'}`}
                  />
                )}
                <span className="truncate">{node.label}</span>
              </span>
              <span className="text-[11px] tabular-nums text-ink-muted group-hover:hidden">
                {node.totalCount}
              </span>
            </button>

            {folder && (
              <div className="flex shrink-0 items-center md:hidden md:group-focus-within:flex md:group-hover:flex">
                <button
                  onClick={() => {
                    setEditingId(folder.id);
                    setEditingName(folder.name);
                  }}
                  className="rounded p-1.5 text-ink-muted hover:bg-surface-hover hover:text-ink-primary md:p-1"
                  title="Renomear"
                  aria-label={`Renomear pasta ${folder.name}`}
                >
                  <Pencil className="h-3.5 w-3.5 md:h-3 md:w-3" />
                </button>
                <button
                  onClick={() => {
                    void confirmAction({
                      title: 'Excluir pasta',
                      message: `Excluir a pasta "${folder.name}"? Os arquivos dentro dela serão movidos para a lixeira.`,
                      confirmLabel: 'Excluir',
                      destructive: true,
                    }).then((ok) => {
                      if (ok) onDeleteFolder(folder.id);
                    });
                  }}
                  className="rounded p-1.5 text-ink-muted hover:bg-warn-soft hover:text-warn md:p-1"
                  title="Excluir"
                  aria-label={`Excluir pasta ${folder.name}`}
                >
                  <Trash2 className="h-3.5 w-3.5 md:h-3 md:w-3" />
                </button>
              </div>
            )}
          </div>

          {hasChildren && isExpanded && (
            <div className="ml-3 mt-0.5 space-y-0.5 border-l border-surface-border/70 pl-1.5">
              {renderFolderTree(node.children, isVault, depth + 1)}
            </div>
          )}
        </div>
      );
    });
  };

  const vaultTree = buildFolderTree(vaultFolders, documents);
  const stackGroups = getStackGroups(stacksPreset);
  const folderNameById = new Map(folders.map((f) => [f.id, f.name]));

  return (
    <>
      {mobileOpen && (
        <div
          className="fixed inset-0 z-30 bg-black/50 md:hidden"
          onClick={onCloseMobile}
          aria-hidden="true"
        />
      )}
      <aside
        className={`fixed inset-y-0 left-0 z-40 flex h-full w-64 max-w-[82vw] shrink-0 flex-col border-r border-surface-border bg-surface-panel shadow-2xl transition-transform duration-200 md:static md:z-auto md:max-w-none md:translate-x-0 md:shadow-none ${
          mobileOpen ? 'translate-x-0' : '-translate-x-full'
        } ${desktopCollapsed ? 'md:hidden' : 'md:w-60'}`}
        style={{
          paddingTop: 'env(safe-area-inset-top)',
          paddingBottom: 'env(safe-area-inset-bottom)',
        }}
      >
      {/* Brand */}
      <div className="flex items-center justify-between px-4 py-4">
        <div className="flex items-center gap-2.5">
          <img
            src={cerneIcon}
            alt="Cerne"
            className="h-7 w-7 rounded-lg object-cover shadow-sm"
          />
          <span className="text-sm font-semibold tracking-tight text-ink-primary">Cerne</span>
        </div>
        {onCloseMobile && (
          <button
            onClick={onCloseMobile}
            className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary md:hidden"
            aria-label="Fechar menu"
          >
            <X className="h-4 w-4" />
          </button>
        )}
      </div>

      {/* Navigation */}
      <div className="flex-1 space-y-6 overflow-y-auto px-3 py-1">
        {/* Cofre E2EE minimalista no topo */}
        <section className="space-y-1">
          <button
            onClick={vaultUnlocked ? onLockVault : onOpenVaultModal}
            className="flex w-full items-center justify-between rounded-lg bg-vault-soft/70 px-2.5 py-2 text-[13px] font-medium text-vault transition hover:bg-vault-soft"
          >
            <span className="flex items-center gap-2">
              {vaultUnlocked ? <Unlock className="h-3.5 w-3.5" /> : <Lock className="h-3.5 w-3.5" />}
              Cofre E2EE
            </span>
            <span className="text-[11px] opacity-80">
              {vaultUnlocked ? 'Trancar' : 'Abrir'}
            </span>
          </button>
          {vaultUnlocked && (
            <div className="space-y-0.5 pl-1 pt-0.5">
              {renderFolderTree(vaultTree, true)}
              <button
                onClick={() => onCreateFolder('vault')}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1 text-[11px] text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
              >
                <FolderPlus className="h-3 w-3" />
                Nova pasta no Cofre
              </button>
            </div>
          )}
        </section>

        {/* Biblioteca */}
        <section className="space-y-0.5">
          <button
            className={navBtn(isSelected({ kind: 'all' }))}
            onClick={() => onSelectFilter({ kind: 'all' })}
          >
            <span className="flex items-center gap-2">
              <BookOpen className="h-3.5 w-3.5" />
              Biblioteca
            </span>
            <span className="text-[11px] text-ink-muted">{publicDocs.length}</span>
          </button>
          <button
            className={navBtn(isSelected({ kind: 'recent' }))}
            onClick={() => onSelectFilter({ kind: 'recent' })}
          >
            <span className="flex items-center gap-2">
              <Clock className="h-3.5 w-3.5" />
              Recentes
            </span>
          </button>
          {(publicDocs.some((d) => d.favorite) || isSelected({ kind: 'favorites' })) && (
            <button
              className={navBtn(isSelected({ kind: 'favorites' }))}
              onClick={() => onSelectFilter({ kind: 'favorites' })}
            >
              <span className="flex items-center gap-2">
                <Star className="h-3.5 w-3.5" />
                Favoritos
              </span>
            </button>
          )}
          {conflictCount > 0 && (
            <button
              className={navBtn(isSelected({ kind: 'conflicts' }))}
              onClick={() => onSelectFilter({ kind: 'conflicts' })}
            >
              <span className="flex items-center gap-2">
                <AlertTriangle className="h-3.5 w-3.5 text-warn" />
                Conflitos
              </span>
              <span className="text-[11px] font-medium text-warn">{conflictCount}</span>
            </button>
          )}
          {(trashedCount > 0 || isSelected({ kind: 'trash' })) && (
            <button
              className={navBtn(isSelected({ kind: 'trash' }))}
              onClick={() => onSelectFilter({ kind: 'trash' })}
            >
              <span className="flex items-center gap-2">
                <Trash2 className="h-3.5 w-3.5" />
                Lixeira
              </span>
              {trashedCount > 0 && <span className="text-[11px] text-ink-muted">{trashedCount}</span>}
            </button>
          )}
        </section>

        {/* Pilhas por tipo (sempre visíveis na barra lateral, estilo Obsidian) */}
        <section className="space-y-0.5">
          <button
            onClick={() => setStacksSectionOpen((o) => !o)}
            className="flex w-full items-center gap-1 rounded px-2.5 pb-1 text-[11px] font-medium text-ink-muted transition hover:text-ink-primary"
          >
            {stacksSectionOpen ? (
              <ChevronDown className="h-3 w-3" />
            ) : (
              <ChevronRight className="h-3 w-3" />
            )}
            Pilhas
          </button>
          {stacksSectionOpen && (
            <div className="space-y-0.5 pl-1">
              {stackGroups.map((group) => {
                const hasChildren = group.children.length > 0;
                const stackKey = `stack:${group.id}`;
                const isExpanded = expandedKeys[stackKey] ?? true;
                const groupDocs = publicDocs.filter((d) => group.formats.includes(d.format));
                const groupActive =
                  activeFilter.kind === 'stack' &&
                  activeFilter.groupId === group.id &&
                  !activeFilter.childId;
                const anyChildActive =
                  activeFilter.kind === 'stack' && activeFilter.groupId === group.id;
                if (groupDocs.length === 0 && !groupActive && !anyChildActive) {
                  return null;
                }

                return (
                  <div key={group.id}>
                    <div className="flex items-center gap-0.5">
                      {hasChildren ? (
                        <button
                          onClick={() => toggleNode(stackKey)}
                          className="shrink-0 rounded p-0.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
                          aria-label={isExpanded ? `Recolher ${group.label}` : `Expandir ${group.label}`}
                        >
                          {isExpanded ? (
                            <ChevronDown className="h-3 w-3" />
                          ) : (
                            <ChevronRight className="h-3 w-3" />
                          )}
                        </button>
                      ) : (
                        <span className="w-4 shrink-0" />
                      )}
                      <button
                        onClick={() => onSelectFilter({ kind: 'stack', groupId: group.id })}
                        className={`${navBtn(groupActive)} min-w-0 flex-1 px-1.5`}
                      >
                        <span className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate font-medium">{group.label}</span>
                        </span>
                        <span className="text-[11px] tabular-nums text-ink-muted">
                          {groupDocs.length}
                        </span>
                      </button>
                    </div>

                    {hasChildren && isExpanded && (
                      <div className="ml-4 mt-0.5 space-y-0.5 border-l border-surface-border/70 pl-1.5">
                        {group.children.map((child) => {
                          const childCount = groupDocs.filter(
                            (d) => classifyDocIntoChild(d, group, folderNameById) === child.id,
                          ).length;
                          const childActive =
                            activeFilter.kind === 'stack' &&
                            activeFilter.groupId === group.id &&
                            activeFilter.childId === child.id;
                          if (childCount === 0 && !childActive) return null;
                          return (
                            <button
                              key={child.id}
                              onClick={() =>
                                onSelectFilter({
                                  kind: 'stack',
                                  groupId: group.id,
                                  childId: child.id,
                                })
                              }
                              className={`${navBtn(childActive)} py-1 text-[12px]`}
                            >
                              <span className="truncate">{child.label}</span>
                              <span className="text-[10px] tabular-nums text-ink-muted">
                                {childCount}
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Botão para abrir a tela dedicada de Pastas & Organização */}
        <section className="space-y-0.5">
          <button
            onClick={() => onSelectFilter({ kind: 'folders' })}
            className={navBtn(isSelected({ kind: 'folders' }))}
          >
            <span className="flex items-center gap-2">
              <FolderOpen className="h-3.5 w-3.5" />
              Pastas &amp; Organizar
            </span>
            <span className="text-[11px] tabular-nums text-ink-muted">
              {publicFolders.length}
            </span>
          </button>
        </section>
      </div>

      {/* Footer minimalista: Sync + Tema */}
      <div className="relative border-t border-surface-border px-3 py-2.5">
        {themeOpen && (
          <div className="absolute bottom-12 left-3 right-3 z-30 rounded-xl border border-surface-border bg-surface-card p-1.5 shadow-xl">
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
                      className="h-2.5 w-2.5 rounded-full border border-black/15"
                      style={{ backgroundColor: t.swatch }}
                    />
                    {t.label}
                  </span>
                  {theme === t.id && <Check className="h-3 w-3" />}
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="flex items-center justify-between">
          <button
            onClick={onToggleSync}
            className="flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
            title="Sincronização (arquivos e páginas de leitura)"
          >
            {syncState === 'offline' ? (
              <>
                <CloudOff className="h-3.5 w-3.5" />
                Offline
              </>
            ) : (
              <>
                <RefreshCw
                  className={`h-3.5 w-3.5 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`}
                />
                {syncState === 'syncing' ? 'Sincronizando' : 'Em dia'}
              </>
            )}
          </button>

          <div className="flex items-center gap-0.5">
            <button
              onClick={() => {
                onOpenHelp();
                onCloseMobile?.();
              }}
              className="rounded-md p-1.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              title="Ajuda, atalhos e Google Drive (F1)"
              aria-label="Abrir ajuda"
            >
              <HelpCircle className="h-4 w-4" />
            </button>
            <button
              onClick={() => setThemeOpen((o) => !o)}
              className="rounded-md p-1.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              title="Tema"
              aria-label="Escolher tema"
            >
              <Palette className="h-4 w-4" />
            </button>
            <button
              onClick={() => {
                onOpenSettings();
                onCloseMobile?.();
              }}
              className="rounded-md p-1.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              title="Configurações"
              aria-label="Abrir configurações"
            >
              <Settings className="h-4 w-4" />
            </button>
          </div>
        </div>
      </div>
    </aside>
    </>
  );
});
