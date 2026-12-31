import {
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderPlus,
  Pencil,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import type { FolderItem, LibraryDocument } from '../lib/cerneApi';
import { confirmAction } from './ConfirmDialog';

interface FolderManagerViewProps {
  folders: FolderItem[];
  documents: LibraryDocument[];
  onCreateFolder: (zone: 'public' | 'vault') => void;
  onCreateNamedFolder?: (name: string) => void;
  onRenameFolder: (id: string, name: string) => void;
  onDeleteFolder: (id: string) => void;
  onMoveDocument: (docId: string, folderId: string) => void;
  onOpenAutoOrganize: () => void;
  onOpenDocument: (docId: string) => void;
}

interface TreeNode {
  key: string;
  label: string;
  fullPath: string;
  folder?: FolderItem;
  children: TreeNode[];
  directCount: number;
  totalCount: number;
}

function buildTree(folders: FolderItem[], documents: LibraryDocument[]): TreeNode[] {
  const roots: TreeNode[] = [];
  const map = new Map<string, TreeNode>();
  const sorted = [...folders].sort((a, b) =>
    a.name.localeCompare(b.name, 'pt-BR', { sensitivity: 'base' }),
  );

  for (const folder of sorted) {
    const directCount = documents.filter((d) => d.folder === folder.id && !d.deletedAt).length;
    const parts = folder.name
      .split('/')
      .map((s) => s.trim())
      .filter(Boolean);
    const segments = parts.length > 0 ? parts : [folder.name];

    let list = roots;
    let path = '';
    for (let i = 0; i < segments.length; i++) {
      const seg = segments[i];
      path = path ? `${path}/${seg}` : seg;
      const key = path.toLowerCase();
      let node = map.get(key);
      if (!node) {
        node = { key, label: seg, fullPath: path, children: [], directCount: 0, totalCount: 0 };
        map.set(key, node);
        list.push(node);
      }
      if (i === segments.length - 1) {
        node.folder = folder;
        node.directCount += directCount;
      }
      list = node.children;
    }
  }

  const calc = (nodes: TreeNode[]): number => {
    let sum = 0;
    for (const n of nodes) {
      n.totalCount = n.directCount + calc(n.children);
      sum += n.totalCount;
    }
    return sum;
  };
  calc(roots);
  return roots;
}

export function FolderManagerView({
  folders,
  documents,
  onCreateFolder,
  onRenameFolder,
  onDeleteFolder,
  onMoveDocument,
  onOpenAutoOrganize,
  onOpenDocument,
}: FolderManagerViewProps) {
  const publicFolders = useMemo(() => folders.filter((f) => f.zone === 'public'), [folders]);
  const publicDocs = useMemo(
    () => documents.filter((d) => d.zone === 'public' && !d.deletedAt),
    [documents],
  );
  const tree = useMemo(() => buildTree(publicFolders, publicDocs), [publicFolders, publicDocs]);

  const [selectedFolderId, setSelectedFolderId] = useState<string | 'ALL'>('ALL');
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState('');
  const [filterText, setFilterText] = useState('');
  const [selectedDocIds, setSelectedDocIds] = useState<Set<string>>(new Set());
  const [bulkTargetId, setBulkTargetId] = useState<string>(publicFolders[0]?.id ?? '');
  const [dragOverId, setDragOverId] = useState<string | null>(null);

  const visibleDocs = useMemo(() => {
    const q = filterText.trim().toLowerCase();
    return publicDocs.filter((d) => {
      if (selectedFolderId !== 'ALL' && d.folder !== selectedFolderId) return false;
      if (q && !d.title.toLowerCase().includes(q) && !d.format.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [publicDocs, selectedFolderId, filterText]);

  const toggleExpanded = (key: string) => {
    setExpanded((prev) => ({ ...prev, [key]: !(prev[key] ?? true) }));
  };

  const toggleDocSelected = (id: string) => {
    setSelectedDocIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleBulkMove = () => {
    const target = bulkTargetId || publicFolders[0]?.id;
    if (!target || selectedDocIds.size === 0) return;
    for (const id of selectedDocIds) {
      onMoveDocument(id, target);
    }
    setSelectedDocIds(new Set());
  };

  const commitRename = (id: string) => {
    const trimmed = editingName.trim();
    if (trimmed) onRenameFolder(id, trimmed);
    setEditingId(null);
  };

  const renderTree = (nodes: TreeNode[]): React.ReactNode =>
    nodes.map((node) => {
      const hasChildren = node.children.length > 0;
      const isOpen = expanded[node.key] ?? true;
      const folder = node.folder;
      const isSelected = folder !== undefined && selectedFolderId === folder.id;

      if (folder && editingId === folder.id) {
        return (
          <div key={folder.id} className="flex items-center gap-1 py-0.5">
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
              <Check className="h-3.5 w-3.5" />
            </button>
            <button
              onClick={() => setEditingId(null)}
              className="rounded p-1 text-ink-muted hover:bg-surface-hover"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        );
      }

      const isDragOver = folder !== undefined && dragOverId === folder.id;

      return (
        <div key={folder?.id ?? `group-${node.key}`}>
          <div
            onDragOver={(e) => {
              if (folder && e.dataTransfer.types.includes('application/x-cerne-doc')) {
                e.preventDefault();
                setDragOverId(folder.id);
              }
            }}
            onDragLeave={() => {
              if (folder && dragOverId === folder.id) setDragOverId(null);
            }}
            onDrop={(e) => {
              if (!folder) return;
              const docId = e.dataTransfer.getData('application/x-cerne-doc');
              setDragOverId(null);
              if (docId) {
                e.preventDefault();
                onMoveDocument(docId, folder.id);
              }
            }}
            className={`group flex items-center gap-1 rounded-lg px-1 py-0.5 transition ${
              isDragOver ? 'bg-accent-soft/60 ring-2 ring-accent' : ''
            }`}
          >
            {hasChildren ? (
              <button
                onClick={() => toggleExpanded(node.key)}
                className="shrink-0 rounded p-0.5 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
              >
                {isOpen ? (
                  <ChevronDown className="h-3.5 w-3.5" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" />
                )}
              </button>
            ) : (
              <span className="w-4 shrink-0" />
            )}

            <button
              onClick={() => {
                if (folder) setSelectedFolderId(folder.id);
                else if (hasChildren) toggleExpanded(node.key);
              }}
              className={`flex min-w-0 flex-1 items-center justify-between rounded-md px-2 py-1.5 text-xs transition ${
                isSelected
                  ? 'bg-accent-soft font-semibold text-accent'
                  : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
              }`}
            >
              <span className="flex min-w-0 items-center gap-2">
                {isOpen && hasChildren ? (
                  <FolderOpen className="h-3.5 w-3.5 shrink-0 opacity-85" />
                ) : (
                  <Folder className="h-3.5 w-3.5 shrink-0 opacity-70" />
                )}
                <span className="truncate">{node.label}</span>
              </span>
              <span className="text-[11px] tabular-nums text-ink-muted group-hover:hidden">
                {node.totalCount}
              </span>
            </button>

            {folder && (
              <div className="flex shrink-0 items-center md:hidden md:group-hover:flex">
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
                      if (ok) {
                        onDeleteFolder(folder.id);
                        if (selectedFolderId === folder.id) setSelectedFolderId('ALL');
                      }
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

          {hasChildren && isOpen && (
            <div className="ml-3.5 mt-0.5 space-y-0.5 border-l border-surface-border pl-2">
              {renderTree(node.children)}
            </div>
          )}
        </div>
      );
    });

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-surface-bg">
      {/* Cabeçalho com ferramentas de organização */}
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-surface-border px-6 py-3.5">
        <div>
          <h2 className="text-sm font-semibold text-ink-primary">
            Pastas &amp; Organização
          </h2>
          <p className="text-[11px] text-ink-muted">
            Arraste arquivos para as pastas ou selecione vários para mover em lote. Use{' '}
            <strong>Auto-organizar</strong> para classificar automaticamente nas Pilhas.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            onClick={() => onCreateFolder('public')}
            className="flex items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-3 py-1.5 text-xs font-medium text-ink-primary transition hover:bg-surface-hover"
          >
            <FolderPlus className="h-3.5 w-3.5" />
            Nova pasta
          </button>
          <button
            onClick={onOpenAutoOrganize}
            className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-semibold text-accent-ink transition hover:opacity-90"
          >
            <Sparkles className="h-3.5 w-3.5" />
            Auto-organizar
          </button>
        </div>
      </div>

      {/* Área principal dividida: no celular empilha verticalmente para boa leitura */}
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden md:flex-row">
        <div className="flex max-h-[36vh] w-full shrink-0 flex-col border-b border-surface-border bg-surface-panel p-3 md:max-h-none md:w-72 md:border-b-0 md:border-r">
          <button
            onClick={() => setSelectedFolderId('ALL')}
            className={`mb-2 flex items-center justify-between rounded-lg px-2.5 py-1.5 text-xs font-medium transition ${
              selectedFolderId === 'ALL'
                ? 'bg-accent-soft text-accent'
                : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
            }`}
          >
            <span>Todas as pastas</span>
            <span className="tabular-nums text-[11px] opacity-75">{publicDocs.length}</span>
          </button>
          <div className="flex-1 space-y-0.5 overflow-y-auto pr-1">{renderTree(tree)}</div>
        </div>

        <div className="flex min-w-0 flex-1 flex-col overflow-hidden p-4">
          {/* Barra de filtro e movimentação em lote */}
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg border border-surface-border bg-surface-card px-2.5 py-2 md:max-w-xs md:py-1.5">
              <Search className="h-3.5 w-3.5 text-ink-muted" />
              <input
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
                placeholder="Filtrar arquivos nesta pasta..."
                className="w-full bg-transparent text-xs text-ink-primary outline-none placeholder:text-ink-muted"
              />
            </div>

            {selectedDocIds.size > 0 && (
              <div className="flex w-full flex-wrap items-center gap-2 rounded-lg border border-accent/40 bg-accent-soft/40 px-2.5 py-1.5 text-xs md:w-auto md:py-1">
                <span className="font-medium text-accent">
                  {selectedDocIds.size} selecionado(s)
                </span>
                <select
                  value={bulkTargetId || publicFolders[0]?.id || ''}
                  onChange={(e) => setBulkTargetId(e.target.value)}
                  className="rounded border border-surface-border bg-surface-card px-2 py-1 text-xs text-ink-primary outline-none"
                >
                  {publicFolders.map((f) => (
                    <option key={f.id} value={f.id}>
                      {f.name}
                    </option>
                  ))}
                </select>
                <button
                  onClick={handleBulkMove}
                  className="rounded-md bg-accent px-2.5 py-1 font-semibold text-accent-ink hover:opacity-90"
                >
                  Mover
                </button>
              </div>
            )}
          </div>

          <div className="flex-1 overflow-y-auto rounded-xl border border-surface-border bg-surface-card">
            {visibleDocs.length === 0 ? (
              <div className="py-12 text-center text-xs text-ink-muted">
                Nenhum arquivo encontrado nesta pasta.
              </div>
            ) : (
              <div className="divide-y divide-surface-border/60">
                {visibleDocs.slice(0, 200).map((doc) => {
                  const checked = selectedDocIds.has(doc.id);
                  const folderName =
                    publicFolders.find((f) => f.id === doc.folder)?.name ?? 'Sem pasta';
                  return (
                    <div
                      key={doc.id}
                      draggable
                      onDragStart={(e) => {
                        e.dataTransfer.setData('application/x-cerne-doc', doc.id);
                      }}
                      className={`flex items-center gap-3 px-3 py-2 text-xs transition hover:bg-surface-hover ${
                        checked ? 'bg-accent-soft/30' : ''
                      }`}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleDocSelected(doc.id)}
                        className="accent-accent"
                      />
                      <button
                        onClick={() => onOpenDocument(doc.id)}
                        className="min-w-0 flex-1 truncate text-left font-medium text-ink-primary hover:underline"
                      >
                        {doc.title}
                      </button>
                      <span className="shrink-0 rounded bg-surface-panel px-1.5 py-0.5 text-[10px] font-medium text-ink-secondary">
                        {doc.format}
                      </span>
                      <span className="hidden w-32 shrink-0 truncate text-right text-[11px] text-ink-muted sm:inline">
                        {folderName}
                      </span>
                    </div>
                  );
                })}
                {visibleDocs.length > 200 && (
                  <div className="px-3 py-2 text-center text-[11px] text-ink-muted">
                    Mostrando os primeiros 200 de {visibleDocs.length} arquivos. Use o filtro acima para refinar.
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
