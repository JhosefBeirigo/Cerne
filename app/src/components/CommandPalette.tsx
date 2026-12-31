import {
  FilePlus2,
  LayoutGrid,
  Lock,
  Palette,
  Search,
  Settings,
  Sparkles,
  Unlock,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { THEMES, type LibraryDocument, type ThemeId } from '../lib/cerneApi';

interface PaletteItem {
  id: string;
  label: string;
  hint?: string;
  group: 'Ações' | 'Documentos' | 'Temas';
  icon: typeof Search;
  run: (shiftKey?: boolean) => void;
}

interface CommandPaletteProps {
  open: boolean;
  documents: LibraryDocument[];
  vaultUnlocked: boolean;
  onClose: () => void;
  onSelectDoc: (id: string) => void;
  onOpenDoc?: (id: string) => void;
  onNewNote: () => void;
  onOpenAutoOrg: () => void;
  onToggleVault: () => void;
  onToggleView: () => void;
  onOpenSettings: () => void;
  onChangeTheme: (theme: ThemeId) => void;
}

export function CommandPalette({
  open,
  documents,
  vaultUnlocked,
  onClose,
  onSelectDoc,
  onOpenDoc,
  onNewNote,
  onOpenAutoOrg,
  onToggleVault,
  onToggleView,
  onOpenSettings,
  onChangeTheme,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery('');
      setActiveIndex(0);
      setTimeout(() => inputRef.current?.focus(), 0);
    }
  }, [open]);

  const items = useMemo<PaletteItem[]>(() => {
    const raw = query.trim();
    const onlyCommands = raw.startsWith('>');
    const q = (onlyCommands ? raw.slice(1) : raw).trim().toLowerCase();

    const actions: PaletteItem[] = [
      {
        id: 'act-note',
        label: 'Nova nota',
        hint: 'Criar .md',
        group: 'Ações',
        icon: FilePlus2,
        run: onNewNote,
      },
      {
        id: 'act-org',
        label: 'Auto-organizar biblioteca',
        hint: 'Regras / Metadados / FTS5',
        group: 'Ações',
        icon: Sparkles,
        run: onOpenAutoOrg,
      },
      {
        id: 'act-vault',
        label: vaultUnlocked ? 'Trancar Cofre E2EE' : 'Destrancar Cofre E2EE',
        group: 'Ações',
        icon: vaultUnlocked ? Lock : Unlock,
        run: onToggleVault,
      },
      {
        id: 'act-view',
        label: 'Alternar visualização (grade / lista)',
        group: 'Ações',
        icon: LayoutGrid,
        run: onToggleView,
      },
      {
        id: 'act-settings',
        label: 'Configurações',
        hint: 'Aparência / Sync / Cofre',
        group: 'Ações',
        icon: Settings,
        run: onOpenSettings,
      },
    ];

    const themeItems: PaletteItem[] = THEMES.map((t) => ({
      id: `theme-${t.id}`,
      label: `Tema: ${t.label}`,
      group: 'Temas',
      icon: Palette,
      run: () => onChangeTheme(t.id),
    }));

    const docItems: PaletteItem[] = onlyCommands
      ? []
      : documents
          .filter((d) => d.zone === 'public' || vaultUnlocked)
          .map((d) => ({
            id: `doc-${d.id}`,
            label: d.title,
            hint: d.author ? `${d.author} · ${d.format}` : d.format,
            group: 'Documentos',
            icon: Search,
            run: (shiftKey?: boolean) => {
              if (!shiftKey && onOpenDoc) {
                onOpenDoc(d.id);
              } else {
                onSelectDoc(d.id);
              }
            },
          }));

    const all = [...actions, ...docItems, ...themeItems];
    if (!q) return all.slice(0, 10);
    return all
      .filter(
        (item) =>
          item.label.toLowerCase().includes(q) ||
          (item.hint?.toLowerCase().includes(q) ?? false),
      )
      .slice(0, 12);
  }, [
    query,
    documents,
    vaultUnlocked,
    onSelectDoc,
    onOpenDoc,
    onNewNote,
    onOpenAutoOrg,
    onToggleVault,
    onToggleView,
    onOpenSettings,
    onChangeTheme,
  ]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  if (!open) return null;

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActiveIndex((i) => (items.length === 0 ? 0 : (i + 1) % items.length));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActiveIndex((i) => (items.length === 0 ? 0 : (i - 1 + items.length) % items.length));
    } else if (e.key === 'Enter' && items[activeIndex]) {
      e.preventDefault();
      items[activeIndex].run(e.shiftKey);
      onClose();
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 px-4 pt-[15vh]"
      onClick={onClose}
    >
      <div
        className="w-full max-w-lg overflow-hidden rounded-2xl border border-surface-border bg-surface-card shadow-2xl"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div className="flex items-center gap-2.5 border-b border-surface-border px-4 py-3">
          <Search className="h-4 w-4 shrink-0 text-ink-muted" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Buscar documento ou digite > para comandos..."
            className="w-full bg-transparent text-sm text-ink-primary outline-none placeholder:text-ink-muted"
          />
          <kbd className="rounded border border-surface-border px-1.5 py-0.5 text-[10px] text-ink-muted">
            ESC
          </kbd>
        </div>

        <div className="max-h-72 overflow-y-auto p-1.5">
          {items.length === 0 ? (
            <div className="py-8 text-center text-xs text-ink-muted">
              Nenhum resultado encontrado.
            </div>
          ) : (
            items.map((item, idx) => {
              const Icon = item.icon;
              const active = idx === activeIndex;
              return (
                <button
                  key={item.id}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onClick={() => {
                    item.run();
                    onClose();
                  }}
                  className={`flex w-full items-center justify-between gap-3 rounded-lg px-3 py-2 text-left text-xs transition ${
                    active
                      ? 'bg-accent-soft text-accent'
                      : 'text-ink-primary hover:bg-surface-hover'
                  }`}
                >
                  <span className="flex min-w-0 items-center gap-2.5">
                    <Icon className="h-3.5 w-3.5 shrink-0 opacity-80" />
                    <span className="truncate font-medium">{item.label}</span>
                  </span>
                  <span className="shrink-0 text-[10px] text-ink-muted">
                    {item.hint ?? item.group}
                  </span>
                </button>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
