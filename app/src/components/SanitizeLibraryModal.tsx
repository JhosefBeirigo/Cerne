import {
  BookImage,
  Check,
  Copy,
  FileText,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import type { LibraryDocument } from '../lib/cerneApi';
import { cleanBookTitle } from '../lib/filenameSanitizer';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';

type SanitizeTab = 'covers' | 'names' | 'duplicates';

interface DuplicateFileDto {
  id: string;
  title: string;
  logical_path: string;
  size_bytes: number;
}

interface DuplicateGroupDto {
  sha256: string;
  size_bytes: number;
  files: DuplicateFileDto[];
}

interface RemoveDuplicatesReport {
  removed_count: number;
  freed_bytes: number;
  permanent: boolean;
}

interface SanitizeLibraryModalProps {
  open: boolean;
  documents: LibraryDocument[];
  coverProgress: { current: number; total: number } | null;
  onClose: () => void;
  onExtractCovers: () => void;
  onStopCovers: () => void;
  onRenameDocument: (id: string, newTitle: string) => void;
  onLibraryChanged: () => void;
  showToast: (msg: string) => void;
}

function formatBytesMb(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

export function SanitizeLibraryModal({
  open,
  documents,
  coverProgress,
  onClose,
  onExtractCovers,
  onStopCovers,
  onRenameDocument,
  onLibraryChanged,
  showToast,
}: SanitizeLibraryModalProps) {
  const [tab, setTab] = useState<SanitizeTab>('covers');
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [dupGroups, setDupGroups] = useState<DuplicateGroupDto[] | null>(null);
  const [dupBusy, setDupBusy] = useState(false);
  const [dupMsg, setDupMsg] = useState<string | null>(null);

  const publicDocs = useMemo(
    () => documents.filter((d) => d.zone === 'public' && !d.deletedAt),
    [documents],
  );

  const missingCovers = useMemo(
    () =>
      publicDocs.filter(
        (d) => (d.format === 'PDF' || d.format === 'EPUB') && !d.coverUrl && !d.hasCover,
      ),
    [publicDocs],
  );

  const renameSuggestions = useMemo(() => {
    const out: Array<{ id: string; format: string; before: string; after: string }> = [];
    for (const d of publicDocs) {
      const cleaned = cleanBookTitle(d.title);
      if (cleaned && cleaned !== d.title) {
        out.push({ id: d.id, format: d.format, before: d.title, after: cleaned });
      }
    }
    return out;
  }, [publicDocs]);

  useEffect(() => {
    if (!open) return;
    setSelectedIds(new Set(renameSuggestions.map((s) => s.id)));
  }, [open, renameSuggestions.length]);

  if (!open) return null;

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleApplyRenames = () => {
    const targets = renameSuggestions.filter((s) => selectedIds.has(s.id));
    if (targets.length === 0) return;
    for (const item of targets) {
      onRenameDocument(item.id, item.after);
    }
    showToast(`${targets.length} nome(s) sanitizado(s)!`);
    setSelectedIds(new Set());
  };

  const handleScanDuplicates = async () => {
    if (!isTauriRuntime()) {
      setDupMsg('Disponível apenas no aplicativo instalado (Linux/Android).');
      return;
    }
    setDupBusy(true);
    setDupMsg(null);
    try {
      const groups = await invokeCommand<DuplicateGroupDto[]>('find_duplicates');
      setDupGroups(groups);
      if (groups.length === 0) {
        setDupMsg('Nenhum arquivo duplicado encontrado! Biblioteca limpa.');
      }
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao procurar duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const handleRemoveDuplicates = async (permanent: boolean) => {
    setDupBusy(true);
    setDupMsg(null);
    try {
      const report = await invokeCommand<RemoveDuplicatesReport>('remove_duplicates', {
        permanent,
      });
      setDupGroups([]);
      setDupMsg(
        report.removed_count > 0
          ? `${report.removed_count} duplicado(s) ${permanent ? 'excluído(s) definitivamente' : 'movido(s) para a lixeira'} (${formatBytesMb(report.freed_bytes)}).`
          : 'Nenhum duplicado para remover.',
      );
      onLibraryChanged();
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao remover duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const tabs: Array<{ id: SanitizeTab; label: string; icon: typeof Sparkles; badge?: number }> = [
    { id: 'covers', label: 'Capas', icon: BookImage, badge: missingCovers.length },
    { id: 'names', label: 'Nomes', icon: FileText, badge: renameSuggestions.length },
    { id: 'duplicates', label: 'Duplicados', icon: Copy },
  ];

  const totalDupCopies =
    dupGroups?.reduce((sum, g) => sum + Math.max(0, g.files.length - 1), 0) ?? 0;
  const totalDupBytes =
    dupGroups?.reduce((sum, g) => sum + g.size_bytes * Math.max(0, g.files.length - 1), 0) ?? 0;

  return (
    <div
      className="cerne-fade-in fixed inset-0 z-50 flex items-end justify-center bg-black/55 p-0 backdrop-blur-sm sm:items-center sm:p-4"
      onClick={onClose}
    >
      <div
        className="cerne-pop flex h-[88dvh] w-full max-w-2xl flex-col overflow-hidden rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:h-[540px] sm:max-h-[88vh] sm:rounded-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between border-b border-surface-border bg-surface-panel px-4 py-3">
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink-primary">Sanitizar Biblioteca</h2>
          </div>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
            aria-label="Fechar"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Tabs */}
        <div className="flex shrink-0 gap-1 border-b border-surface-border bg-surface-panel/60 px-3 py-2">
          {tabs.map((item) => {
            const Icon = item.icon;
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setTab(item.id)}
                className={`flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                  active
                    ? 'bg-accent-soft text-accent'
                    : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                {item.label}
                {typeof item.badge === 'number' && item.badge > 0 && (
                  <span className="ml-0.5 rounded-full bg-surface-bg px-1.5 py-0.5 text-[10px] tabular-nums text-ink-muted">
                    {item.badge}
                  </span>
                )}
              </button>
            );
          })}
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto p-4 text-xs">
          {tab === 'covers' && (
            <div className="space-y-4">
              <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
                <div className="text-sm font-semibold text-ink-primary">
                  {missingCovers.length === 0
                    ? 'Todos os PDFs e EPUBs já possuem capa!'
                    : `${missingCovers.length} livro(s)/PDF(s) sem capa`}
                </div>
                <p className="mt-1 text-[11px] leading-relaxed text-ink-muted">
                  Extrai capas automaticamente em segundo plano usando os arquivos locais
                  (<code>JSZip</code> para EPUB e <code>pdfjs-dist</code> / <code>mutool</code> para PDF),
                  sem enviar nenhum arquivo para a internet.
                </p>

                {coverProgress ? (
                  <div className="mt-4 space-y-2">
                    <div className="flex items-center justify-between text-[11px]">
                      <span className="font-medium text-ink-primary">
                        Extraindo capas… {coverProgress.current}/{coverProgress.total}
                      </span>
                      <button
                        onClick={onStopCovers}
                        className="font-medium text-warn hover:underline"
                      >
                        Parar
                      </button>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-surface-panel">
                      <div
                        className="h-full rounded-full bg-accent transition-all duration-150"
                        style={{
                          width: `${Math.round((coverProgress.current / Math.max(1, coverProgress.total)) * 100)}%`,
                        }}
                      />
                    </div>
                  </div>
                ) : (
                  <button
                    onClick={onExtractCovers}
                    disabled={missingCovers.length === 0}
                    className="mt-4 flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-40 sm:w-auto"
                  >
                    <BookImage className="h-4 w-4" />
                    Buscar capas automaticamente
                  </button>
                )}
              </div>

              <p className="text-[11px] text-ink-muted">
                Dica: para buscar capa + sinopse + categorias na internet de um livro específico,
                toque no livro e clique em <strong>Buscar online</strong>.
              </p>
            </div>
          )}

          {tab === 'names' && (
            <div className="space-y-3">
              {renameSuggestions.length === 0 ? (
                <div className="rounded-xl border border-surface-border bg-surface-bg p-5 text-center text-ink-muted">
                  <Check className="mx-auto mb-2 h-6 w-6 text-accent" />
                  Todos os nomes de livros e arquivos já estão limpos!
                </div>
              ) : (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] text-ink-muted">
                      {renameSuggestions.length} nome(s) com ruído detectado (ex.: <code>_</code>, <code>z-lib</code>, <code>(1)</code>)
                    </span>
                    <button
                      onClick={handleApplyRenames}
                      disabled={selectedIds.size === 0}
                      className="rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-40"
                    >
                      Renomear {selectedIds.size} item(ns)
                    </button>
                  </div>

                  <div className="space-y-2">
                    {renameSuggestions.map((s) => {
                      const checked = selectedIds.has(s.id);
                      return (
                        <label
                          key={s.id}
                          className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-surface-border bg-surface-bg p-3 transition hover:border-accent/40"
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => toggleSelect(s.id)}
                            className="mt-0.5 h-4 w-4 accent-accent"
                          />
                          <div className="min-w-0 flex-1 space-y-1">
                            <div className="flex items-center gap-1.5">
                              <span className="rounded bg-surface-panel px-1.5 py-0.5 text-[10px] font-semibold text-ink-muted">
                                {s.format}
                              </span>
                            </div>
                            <div className="truncate text-[11px] text-ink-muted line-through">
                              {s.before}
                            </div>
                            <div className="truncate text-xs font-medium text-ink-primary">
                              → {s.after}
                            </div>
                          </div>
                        </label>
                      );
                    })}
                  </div>
                </>
              )}
            </div>
          )}

          {tab === 'duplicates' && (
            <div className="space-y-4">
              <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
                <div className="text-sm font-semibold text-ink-primary">
                  Remoção segura de duplicados (SHA-256)
                </div>
                <p className="mt-1 text-[11px] leading-relaxed text-ink-muted">
                  Compara o conteúdo exato byte a byte de cada arquivo da Zona Pública.
                  Mantém 1 cópia original e remove apenas cópias 100% idênticas.
                </p>
                <div className="mt-3 flex flex-wrap gap-2">
                  <button
                    onClick={() => void handleScanDuplicates()}
                    disabled={dupBusy}
                    className="rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-50"
                  >
                    {dupBusy ? 'Verificando…' : 'Procurar duplicados'}
                  </button>
                  {totalDupCopies > 0 && (
                    <>
                      <button
                        onClick={() => void handleRemoveDuplicates(false)}
                        disabled={dupBusy}
                        className="flex items-center gap-1 rounded-lg border border-surface-border bg-surface-card px-3 py-1.5 font-medium text-ink-primary transition hover:bg-surface-hover disabled:opacity-50"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        Mover {totalDupCopies} p/ lixeira ({formatBytesMb(totalDupBytes)})
                      </button>
                      <button
                        onClick={() => void handleRemoveDuplicates(true)}
                        disabled={dupBusy}
                        className="rounded-lg bg-warn px-3 py-1.5 font-medium text-white transition hover:opacity-90 disabled:opacity-50"
                      >
                        Excluir definitivo
                      </button>
                    </>
                  )}
                </div>
              </div>

              {dupMsg && (
                <div className="rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-[11px] text-ink-secondary">
                  {dupMsg}
                </div>
              )}

              {dupGroups && dupGroups.length > 0 && (
                <div className="space-y-2">
                  {dupGroups.map((group) => (
                    <div
                      key={group.sha256}
                      className="rounded-xl border border-surface-border bg-surface-bg p-3"
                    >
                      <div className="mb-1.5 flex items-center justify-between text-[11px] text-ink-muted">
                        <span>{group.files.length} cópias idênticas</span>
                        <span className="font-medium text-ink-primary">
                          {formatBytesMb(group.size_bytes)} cada
                        </span>
                      </div>
                      <ul className="space-y-1 text-[11px]">
                        {group.files.map((f, idx) => (
                          <li
                            key={f.id}
                            className={`flex items-center justify-between gap-2 ${
                              idx === 0 ? 'font-medium text-ink-primary' : 'text-ink-muted line-through'
                            }`}
                          >
                            <span className="truncate">{f.title}</span>
                            <span className="shrink-0 text-[10px]">
                              {idx === 0 ? 'Manter' : 'Duplicado'}
                            </span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
