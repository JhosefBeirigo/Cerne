import { FolderPlus, LayoutGrid, List, Search, Upload } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { DetailPanel } from './components/DetailPanel';
import { DocumentList } from './components/DocumentList';
import { Sidebar, type NavFilter } from './components/Sidebar';
import { VaultUnlockModal } from './components/VaultUnlockModal';
import {
  INITIAL_DOCUMENTS,
  INITIAL_FOLDERS,
  type LibraryDocument,
  type SyncState,
} from './lib/cerneApi';

export function App() {
  const [documents, setDocuments] = useState<LibraryDocument[]>(INITIAL_DOCUMENTS);
  const [activeFilter, setActiveFilter] = useState<NavFilter>({ kind: 'all' });
  const [searchQuery, setSearchQuery] = useState('');
  const [viewMode, setViewMode] = useState<'list' | 'grid'>('list');
  const [selectedId, setSelectedId] = useState<string | null>(INITIAL_DOCUMENTS[0].id);
  const [vaultUnlocked, setVaultUnlocked] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [syncState, setSyncState] = useState<SyncState>('offline');
  const [darkMode, setDarkMode] = useState(true);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    document.documentElement.classList.toggle('dark', darkMode);
  }, [darkMode]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const conflictCount = useMemo(
    () => documents.filter((d) => d.zone === 'public' && d.conflict).length,
    [documents],
  );
  const totalPublicCount = useMemo(
    () => documents.filter((d) => d.zone === 'public').length,
    [documents],
  );

  const filteredDocuments = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return documents.filter((doc) => {
      if (doc.zone === 'vault' && !vaultUnlocked) return false;

      if (activeFilter.kind === 'all' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'recent' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'favorites' && !doc.favorite) return false;
      if (activeFilter.kind === 'conflicts' && !doc.conflict) return false;
      if (activeFilter.kind === 'folder' && doc.folder !== activeFilter.folderId) return false;

      if (!q) return true;
      return (
        doc.title.toLowerCase().includes(q) ||
        doc.logicalPath.toLowerCase().includes(q) ||
        doc.excerpt.toLowerCase().includes(q)
      );
    });
  }, [documents, activeFilter, searchQuery, vaultUnlocked]);

  const selectedDoc = useMemo(
    () => filteredDocuments.find((d) => d.id === selectedId) ?? null,
    [filteredDocuments, selectedId],
  );

  const heading = useMemo(() => {
    switch (activeFilter.kind) {
      case 'all':
        return 'Todos os itens';
      case 'recent':
        return 'Recentes';
      case 'favorites':
        return 'Favoritos';
      case 'conflicts':
        return 'Conflitos';
      case 'folder':
        return INITIAL_FOLDERS.find((f) => f.id === activeFilter.folderId)?.name ?? 'Pasta';
    }
  }, [activeFilter]);

  const handleLockVault = () => {
    setVaultUnlocked(false);
    if (
      activeFilter.kind === 'folder' &&
      INITIAL_FOLDERS.find((f) => f.id === activeFilter.folderId)?.zone === 'vault'
    ) {
      setActiveFilter({ kind: 'all' });
    }
  };

  const handleToggleFavorite = (id: string) => {
    setDocuments((prev) =>
      prev.map((d) => (d.id === id ? { ...d, favorite: !d.favorite } : d)),
    );
  };

  const handleToggleSync = () => {
    setSyncState((prev) => {
      if (prev === 'offline') return 'syncing';
      if (prev === 'syncing') return 'synced';
      return 'offline';
    });
  };

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-surface-bg text-ink-primary">
      <Sidebar
        folders={INITIAL_FOLDERS}
        activeFilter={activeFilter}
        onSelectFilter={setActiveFilter}
        vaultUnlocked={vaultUnlocked}
        onOpenVaultModal={() => setVaultModalOpen(true)}
        onLockVault={handleLockVault}
        conflictCount={conflictCount}
        totalPublicCount={totalPublicCount}
        syncState={syncState}
        onToggleSync={handleToggleSync}
        darkMode={darkMode}
        onToggleDark={() => setDarkMode((d) => !d)}
      />

      <main className="flex min-w-0 flex-1 flex-col">
        {/* Top bar */}
        <header className="flex h-14 shrink-0 items-center justify-between gap-4 border-b border-surface-border bg-surface-bg px-5">
          <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg border border-surface-border bg-surface-card px-3 py-1.5">
            <Search className="h-4 w-4 shrink-0 text-ink-muted" />
            <input
              ref={searchRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Buscar títulos, caminhos e conteúdo (FTS5)..."
              className="w-full bg-transparent text-sm text-ink-primary outline-none placeholder:text-ink-muted"
            />
            <kbd className="hidden rounded border border-surface-border px-1.5 py-0.5 text-[10px] font-medium text-ink-muted sm:inline">
              Ctrl K
            </kbd>
          </div>

          <div className="flex items-center gap-2">
            <button
              className="hidden items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary sm:flex"
              title="Nova pasta"
            >
              <FolderPlus className="h-3.5 w-3.5" />
              Pasta
            </button>
            <button className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90">
              <Upload className="h-3.5 w-3.5" />
              Importar
            </button>
          </div>
        </header>

        {/* Subheader */}
        <div className="flex items-center justify-between border-b border-surface-border px-5 py-2.5">
          <div className="flex items-baseline gap-2">
            <h1 className="text-sm font-semibold text-ink-primary">{heading}</h1>
            <span className="text-xs text-ink-muted">
              {filteredDocuments.length}{' '}
              {filteredDocuments.length === 1 ? 'item' : 'itens'}
            </span>
          </div>
          <div className="flex items-center rounded-lg border border-surface-border bg-surface-card p-0.5">
            <button
              onClick={() => setViewMode('list')}
              className={`rounded p-1 transition ${
                viewMode === 'list'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em lista"
            >
              <List className="h-3.5 w-3.5" />
            </button>
            <button
              onClick={() => setViewMode('grid')}
              className={`rounded p-1 transition ${
                viewMode === 'grid'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em grade"
            >
              <LayoutGrid className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {/* Content */}
        <div className="flex-1 overflow-y-auto">
          <DocumentList
            documents={filteredDocuments}
            selectedId={selectedId}
            onSelect={setSelectedId}
            viewMode={viewMode}
          />
        </div>
      </main>

      {selectedDoc && (
        <DetailPanel
          document={selectedDoc}
          onClose={() => setSelectedId(null)}
          onToggleFavorite={handleToggleFavorite}
        />
      )}

      <VaultUnlockModal
        open={vaultModalOpen}
        onClose={() => setVaultModalOpen(false)}
        onUnlock={() => {
          setVaultUnlocked(true);
          setVaultModalOpen(false);
          setActiveFilter({ kind: 'folder', folderId: 'vault-pessoal' });
        }}
      />
    </div>
  );
}

export default App;
