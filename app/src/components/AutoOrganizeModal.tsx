import { ArrowRight, Plus, Sparkles, Trash2, Undo2, X } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import {
  suggestByFtsTerms,
  suggestByMetadata,
  suggestByRules,
  type AutoRule,
  type MoveSuggestion,
} from '../lib/autoOrganize';
import { ALL_FORMATS, type FolderItem, type LibraryDocument } from '../lib/cerneApi';

interface AutoOrganizeModalProps {
  open: boolean;
  documents: LibraryDocument[];
  folders: FolderItem[];
  rules: AutoRule[];
  canUndo: boolean;
  onUpdateRules: (rules: AutoRule[]) => void;
  onApplyMoves: (moves: MoveSuggestion[]) => void;
  onCreateTermFolder: (term: string, docIds: string[]) => void;
  onUndo: () => void;
  onClose: () => void;
}

type Tab = 'rules' | 'metadata' | 'terms';

export function AutoOrganizeModal({
  open,
  documents,
  folders,
  rules,
  canUndo,
  onUpdateRules,
  onApplyMoves,
  onCreateTermFolder,
  onUndo,
  onClose,
}: AutoOrganizeModalProps) {
  const [tab, setTab] = useState<Tab>('rules');
  const [newField, setNewField] = useState<'format' | 'title' | 'content'>('format');
  const [newValue, setNewValue] = useState('PDF');
  const [newTarget, setNewTarget] = useState('livros');
  const [newCategoryName, setNewCategoryName] = useState('');

  const RULE_FORMATS = useMemo(
    () => Array.from(new Set([...ALL_FORMATS, 'ODT', 'XLSX', 'ODS', 'XLS', 'HTML'])),
    [],
  );

  const publicFolders = useMemo(() => folders.filter((f) => f.zone === 'public'), [folders]);
  const ruleSuggestions = useMemo(
    () => suggestByRules(documents, folders, rules),
    [documents, folders, rules],
  );
  const metadataSuggestions = useMemo(
    () => suggestByMetadata(documents, folders),
    [documents, folders],
  );
  const termClusters = useMemo(() => suggestByFtsTerms(documents), [documents]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  const handleAddRule = () => {
    const val = newField === 'format' ? newValue || 'PDF' : newValue.trim();
    if (!val) return;
    const customName = newCategoryName.trim();
    const targetFolderId = customName
      ? `cat-${customName.toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g, '').replace(/[^a-z0-9]+/g, '-')}`
      : publicFolders.some((f) => f.id === newTarget)
        ? newTarget
        : (publicFolders[0]?.id ?? 'livros');

    onUpdateRules([
      ...rules,
      {
        id: `rule-${Date.now()}`,
        enabled: true,
        field: newField,
        value: val,
        targetFolderId,
        targetFolderName: customName || undefined,
      },
    ]);
    setNewValue('');
    setNewCategoryName('');
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      className="fixed inset-0 z-50 flex items-end justify-center bg-black/55 p-0 sm:items-center sm:p-4"
      onClick={onClose}
    >
      <div
        className="flex max-h-[90dvh] w-full max-w-xl flex-col rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:max-h-[85vh] sm:rounded-2xl"
        style={{ paddingBottom: 'env(safe-area-inset-bottom)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-surface-border px-5 py-4">
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink-primary">Auto-organização (Offline)</h2>
          </div>
          <div className="flex items-center gap-2">
            {canUndo && (
              <button
                onClick={onUndo}
                className="flex items-center gap-1 rounded-lg border border-surface-border px-2.5 py-1 text-xs text-ink-secondary hover:bg-surface-hover"
              >
                <Undo2 className="h-3.5 w-3.5" />
                Desfazer
              </button>
            )}
            <button
              onClick={onClose}
              className="rounded-md p-1 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Fechar"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="flex gap-1 border-b border-surface-border px-5 py-2 text-xs font-medium">
          {(
            [
              ['rules', `Regras (${ruleSuggestions.length})`],
              ['metadata', `Metadados (${metadataSuggestions.length})`],
              ['terms', `Termos FTS5 (${termClusters.length})`],
            ] as [Tab, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              onClick={() => setTab(id)}
              className={`rounded-lg px-3 py-1.5 transition ${
                tab === id
                  ? 'bg-accent-soft text-accent'
                  : 'text-ink-muted hover:bg-surface-hover hover:text-ink-primary'
              }`}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto p-5 text-xs">
          <p className="text-[11px] text-ink-muted">
            Funciona 100% localmente e nunca lê ou move arquivos do Cofre E2EE.
          </p>

          {tab === 'rules' && (
            <>
              <div className="space-y-1.5">
                {rules.map((rule) => {
                  const targetName =
                    publicFolders.find((f) => f.id === rule.targetFolderId)?.name ??
                    rule.targetFolderName ??
                    rule.targetFolderId;
                  return (
                    <div
                      key={rule.id}
                      className="flex items-center justify-between gap-2 rounded-lg border border-surface-border bg-surface-bg px-3 py-2"
                    >
                      <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                        <input
                          type="checkbox"
                          checked={rule.enabled}
                          onChange={() =>
                            onUpdateRules(
                              rules.map((r) =>
                                r.id === rule.id ? { ...r, enabled: !r.enabled } : r,
                              ),
                            )
                          }
                          className="accent-accent"
                        />
                        <span className="truncate text-ink-primary">
                          {rule.field === 'format'
                            ? `Formato ${rule.value}`
                            : rule.field === 'title'
                              ? `Título: "${rule.value}"`
                              : `No texto: "${rule.value}"`}
                        </span>
                        <ArrowRight className="h-3 w-3 shrink-0 text-ink-muted" />
                        <span className="truncate font-medium text-accent">{targetName}</span>
                      </label>
                      <button
                        onClick={() => onUpdateRules(rules.filter((r) => r.id !== rule.id))}
                        className="rounded p-1 text-ink-muted hover:bg-warn-soft hover:text-warn"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  );
                })}
              </div>

              <div className="space-y-2 rounded-lg border border-dashed border-surface-border p-3">
                <div className="flex flex-wrap items-center gap-2">
                  <select
                    value={newField}
                    onChange={(e) => {
                      const next = e.target.value as 'format' | 'title' | 'content';
                      setNewField(next);
                      setNewValue(next === 'format' ? 'PDF' : '');
                    }}
                    className="rounded border border-surface-border bg-surface-bg px-2 py-1 text-ink-primary outline-none"
                  >
                    <option value="format">Formato / Extensão (PDF, EPUB...)</option>
                    <option value="title">No título</option>
                    <option value="content">Dentro da página (texto)</option>
                  </select>
                  {newField === 'format' ? (
                    <select
                      value={newValue || 'PDF'}
                      onChange={(e) => setNewValue(e.target.value)}
                      className="rounded border border-surface-border bg-surface-bg px-2 py-1 text-ink-primary outline-none"
                    >
                      {RULE_FORMATS.map((fmt) => (
                        <option key={fmt} value={fmt}>
                          .{fmt.toLowerCase()} ({fmt})
                        </option>
                      ))}
                    </select>
                  ) : (
                    <input
                      value={newValue}
                      onChange={(e) => setNewValue(e.target.value)}
                      placeholder={
                        newField === 'content'
                          ? 'ex.: nota fiscal, danfe, cnpj'
                          : 'palavra-chave no título'
                      }
                      className="min-w-[160px] flex-1 rounded border border-surface-border bg-surface-bg px-2 py-1 text-ink-primary outline-none"
                    />
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <ArrowRight className="h-3.5 w-3.5 text-ink-muted" />
                  <select
                    value={newTarget}
                    disabled={newCategoryName.trim().length > 0}
                    onChange={(e) => setNewTarget(e.target.value)}
                    className="rounded border border-surface-border bg-surface-bg px-2 py-1 text-ink-primary outline-none disabled:opacity-40"
                  >
                    {publicFolders.map((f) => (
                      <option key={f.id} value={f.id}>
                        {f.name}
                      </option>
                    ))}
                  </select>
                  <input
                    value={newCategoryName}
                    onChange={(e) => setNewCategoryName(e.target.value)}
                    placeholder="ou nova categoria (ex.: Notas Fiscais)"
                    className="min-w-[150px] flex-1 rounded border border-surface-border bg-surface-bg px-2 py-1 text-ink-primary outline-none"
                  />
                  <button
                    onClick={handleAddRule}
                    className="flex items-center gap-1 rounded bg-accent px-2.5 py-1 font-medium text-accent-ink hover:opacity-90"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    Adicionar
                  </button>
                </div>
              </div>

              <SuggestionPreview suggestions={ruleSuggestions} />
            </>
          )}

          {tab === 'metadata' && (
            <SuggestionPreview
              suggestions={metadataSuggestions}
              emptyText="Todos os itens com metadado de autor já estão organizados."
            />
          )}

          {tab === 'terms' && (
            <div className="space-y-2">
              {termClusters.length === 0 ? (
                <p className="py-6 text-center text-ink-muted">
                  Nenhum termo recorrente encontrado ainda.
                </p>
              ) : (
                termClusters.map((cluster) => (
                  <div
                    key={cluster.term}
                    className="flex items-center justify-between gap-3 rounded-lg border border-surface-border bg-surface-bg p-3"
                  >
                    <div className="min-w-0">
                      <div className="font-medium text-ink-primary">
                        #{cluster.term}{' '}
                        <span className="font-normal text-ink-muted">
                          ({cluster.docIds.length} itens)
                        </span>
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-ink-muted">
                        {cluster.docTitles.join(' · ')}
                      </div>
                    </div>
                    <button
                      onClick={() => {
                        onCreateTermFolder(cluster.term, cluster.docIds);
                        onClose();
                      }}
                      className="shrink-0 rounded-lg bg-accent-soft px-2.5 py-1 font-medium text-accent hover:opacity-90"
                    >
                      Criar pasta
                    </button>
                  </div>
                ))
              )}
            </div>
          )}
        </div>

        {/* Rodapé fixo sempre visível para aplicar as regras sem precisar rolar */}
        {(tab === 'rules' || tab === 'metadata') && (
          <div className="flex items-center justify-between border-t border-surface-border bg-surface-panel px-5 py-3 text-xs">
            <span className="text-ink-muted">
              {(() => {
                const activeCount =
                  tab === 'rules' ? ruleSuggestions.length : metadataSuggestions.length;
                return activeCount === 0
                  ? 'Nenhuma movimentação pendente.'
                  : `${activeCount} ${activeCount === 1 ? 'arquivo pronto' : 'arquivos prontos'} para organizar`;
              })()}
            </span>
            <button
              disabled={
                (tab === 'rules' ? ruleSuggestions.length : metadataSuggestions.length) === 0
              }
              onClick={() => {
                const list = tab === 'rules' ? ruleSuggestions : metadataSuggestions;
                if (list.length > 0) {
                  onApplyMoves(list);
                  onClose();
                }
              }}
              className="rounded-lg bg-accent px-4 py-2 font-semibold text-accent-ink transition hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
            >
              Aplicar organização (
              {tab === 'rules' ? ruleSuggestions.length : metadataSuggestions.length})
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

function SuggestionPreview({
  suggestions,
  emptyText = 'Nenhuma movimentação pendente com as regras atuais.',
}: {
  suggestions: MoveSuggestion[];
  emptyText?: string;
}) {
  if (suggestions.length === 0) {
    return <p className="py-4 text-center text-ink-muted">{emptyText}</p>;
  }
  const previewLimit = 50;
  const shown = suggestions.slice(0, previewLimit);
  const hiddenCount = suggestions.length - shown.length;
  return (
    <div className="space-y-2 border-t border-surface-border pt-3">
      <div className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
        Pré-visualização ({suggestions.length})
      </div>
      <div className="space-y-1">
        {shown.map((s) => (
          <div
            key={s.docId}
            className="flex items-center justify-between gap-2 rounded-lg bg-surface-bg px-3 py-1.5"
          >
            <span className="truncate font-medium text-ink-primary">{s.docTitle}</span>
            <span className="shrink-0 text-[11px] text-ink-muted">
              {s.reason} → <span className="font-medium text-accent">{s.toFolderName}</span>
            </span>
          </div>
        ))}
        {hiddenCount > 0 && (
          <div className="py-1 text-center text-[11px] text-ink-muted">
            ... e mais {hiddenCount} {hiddenCount === 1 ? 'arquivo' : 'arquivos'}
          </div>
        )}
      </div>
    </div>
  );
}
