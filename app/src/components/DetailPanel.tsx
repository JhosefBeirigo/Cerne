import {
  AlertTriangle,
  BookOpen,
  ExternalLink,
  Globe,
  ImagePlus,
  Lock,
  RotateCcw,
  Star,
  Trash2,
  X,
} from 'lucide-react';
import { memo, useEffect, useMemo, useRef, useState, type ChangeEvent } from 'react';
import { formatBytes, type LibraryDocument } from '../lib/cerneApi';
import { getCachedCover, getCoverProtocolUrl, loadCoverLazy, resizeCoverDataUrl } from '../lib/coverCache';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import {
  extractSmartDocSummary,
  fetchBookMetadataOnline,
  fetchCoverAsDataUrl,
  type OnlineBookMetadata,
} from '../lib/metadataEnricher';

interface DetailPanelProps {
  document: LibraryDocument;
  onClose: () => void;
  onOpenReader: (id: string) => void;
  onOpenConflict: (id: string) => void;
  onToggleFavorite: (id: string) => void;
  onUpdateCover: (id: string, coverUrl: string) => void;
  onDelete: (id: string) => void;
  onRestore: (id: string) => void;
}

export const DetailPanel = memo(function DetailPanel({
  document,
  onClose,
  onOpenReader,
  onOpenConflict,
  onToggleFavorite,
  onUpdateCover,
  onDelete,
  onRestore,
}: DetailPanelProps) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [lazyCover, setLazyCover] = useState<string | null>(null);
  const [onlineMeta, setOnlineMeta] = useState<OnlineBookMetadata | null>(null);
  const [metaLoading, setMetaLoading] = useState(false);
  const [metaMsg, setMetaMsg] = useState<string | null>(null);

  useEffect(() => {
    setMetaMsg(null);
    setOnlineMeta(null);
    let cancelled = false;
    const key = `meta.${document.id}`;
    const isValidMeta = (v: unknown): v is OnlineBookMetadata =>
      Boolean(v && typeof v === 'object' && !Array.isArray(v));
    if (isTauriRuntime()) {
      void invokeCommand<string | null>('get_setting', { key })
        .then((saved) => {
          if (cancelled) return;
          if (saved) {
            try {
              const parsed: unknown = JSON.parse(saved);
              if (isValidMeta(parsed)) {
                setOnlineMeta(parsed);
                return;
              }
            } catch {
              // ignore corrupted JSON
            }
          }
          // Migra eventual cache antigo do localStorage para o SQLite e remove chave legada.
          try {
            const legacy = localStorage.getItem(`cerne.meta.${document.id}`);
            if (legacy) {
              const parsed: unknown = JSON.parse(legacy);
              if (isValidMeta(parsed)) {
                setOnlineMeta(parsed);
                void invokeCommand('set_setting', { key, value: legacy })
                  .then(() => {
                    try {
                      localStorage.removeItem(`cerne.meta.${document.id}`);
                    } catch {
                      // ignore
                    }
                  })
                  .catch(() => {});
                return;
              }
            }
          } catch {
            // ignore
          }
          setOnlineMeta(null);
        })
        .catch(() => {
          if (!cancelled) setOnlineMeta(null);
        });
      return () => {
        cancelled = true;
      };
    }
    try {
      const saved = localStorage.getItem(`cerne.meta.${document.id}`);
      const parsed: unknown = saved ? JSON.parse(saved) : null;
      setOnlineMeta(isValidMeta(parsed) ? parsed : null);
    } catch {
      setOnlineMeta(null);
    }
  }, [document.id]);

  const smartSummary = useMemo(
    () => extractSmartDocSummary(document.title, document.excerpt, document.format),
    [document.title, document.excerpt, document.format],
  );

  const handleFetchOnlineMeta = async () => {
    setMetaLoading(true);
    setMetaMsg(null);
    try {
      const result = await fetchBookMetadataOnline(document.title, document.author);
      if (!result) {
        setMetaMsg('Nenhum resultado encontrado online.');
        return;
      }
      setOnlineMeta(result);
      const serialized = JSON.stringify(result);
      let saveWarning = '';
      if (isTauriRuntime()) {
        try {
          await invokeCommand('set_setting', { key: `meta.${document.id}`, value: serialized });
        } catch {
          saveWarning = ' (não salvo no banco)';
        }
      } else {
        try {
          localStorage.setItem(`cerne.meta.${document.id}`, serialized);
        } catch {
          saveWarning = ' (limite de storage atingido)';
        }
      }
      if (result.coverUrl && !effectiveCover) {
        const dataUrl = await fetchCoverAsDataUrl(result.coverUrl);
        if (dataUrl) {
          onUpdateCover(document.id, dataUrl);
        }
      }
      setMetaMsg(`Encontrado via ${result.source}${saveWarning}`);
    } catch {
      setMetaMsg('Sem conexão ou bloqueado.');
    } finally {
      setMetaLoading(false);
    }
  };

  useEffect(() => {
    if (document.coverUrl) {
      setLazyCover(document.coverUrl);
      return;
    }
    if (!document.hasCover) {
      setLazyCover(null);
      return;
    }
    if (isTauriRuntime()) {
      setLazyCover(getCoverProtocolUrl(document.id, document.coverVersion));
      return;
    }
    const hit = getCachedCover(document.id, document.coverVersion);
    if (hit !== undefined) {
      setLazyCover(hit);
      return;
    }
    let cancelled = false;
    void loadCoverLazy(document.id).then((url) => {
      if (!cancelled) setLazyCover(url);
    });
    return () => {
      cancelled = true;
    };
  }, [document.id, document.coverUrl, document.hasCover, document.coverVersion]);

  const effectiveCover = document.coverUrl ?? lazyCover;

  const handleCoverFile = (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const allowed = ['image/png', 'image/jpeg', 'image/webp'];
    if (!allowed.includes(file.type) || file.size > 4 * 1024 * 1024) {
      e.target.value = '';
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string' && reader.result.startsWith('data:image/')) {
        void resizeCoverDataUrl(reader.result).then((resized) => {
          onUpdateCover(document.id, resized);
        });
      }
    };
    reader.readAsDataURL(file);
    e.target.value = '';
  };

  return (
    <>
      <div
        className="cerne-fade-in fixed inset-0 z-20 bg-black/45 lg:hidden"
        onClick={onClose}
        aria-hidden="true"
      />
      <aside
        className="cerne-slide-in-right fixed inset-y-0 right-0 z-30 flex h-full w-[86vw] max-w-[340px] shrink-0 flex-col border-l border-surface-border bg-surface-panel shadow-2xl lg:static lg:z-auto lg:w-80 lg:max-w-none lg:animate-none lg:shadow-none"
        style={{
          paddingTop: 'env(safe-area-inset-top)',
          paddingBottom: 'env(safe-area-inset-bottom)',
        }}
      >
      <div className="flex items-center justify-between border-b border-surface-border px-3.5 py-2.5 sm:px-4 sm:py-3">
        <span className="text-xs font-semibold uppercase tracking-wider text-ink-muted">
          Detalhes
        </span>
        <button
          onClick={onClose}
          className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
          aria-label="Fechar detalhes"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="flex-1 space-y-3 overflow-y-auto p-3.5 sm:space-y-4 sm:p-4">
        {effectiveCover && (
          <div className="mx-auto aspect-[2/3] w-24 overflow-hidden rounded-lg border border-surface-border shadow-sm sm:w-32">
            <img
              src={effectiveCover}
              alt={`Capa de ${document.title}`}
              className="cerne-fade-in h-full w-full object-cover"
            />
          </div>
        )}

        <div>
          <div className="flex items-center gap-2">
            <span className="rounded bg-accent-soft px-2 py-0.5 text-[11px] font-semibold text-accent">
              {document.format}
            </span>
            {document.zone === 'vault' && (
              <span className="inline-flex items-center gap-1 rounded bg-vault-soft px-2 py-0.5 text-[11px] font-medium text-vault">
                <Lock className="h-3 w-3" /> E2EE
              </span>
            )}
          </div>
          <h2 className="mt-2.5 text-base font-semibold text-ink-primary">{document.title}</h2>
          {document.author && <p className="text-xs text-ink-secondary">{document.author}</p>}
          <p className="mt-1 break-all font-mono text-[11px] text-ink-muted">
            {document.logicalPath}
          </p>
        </div>

        {/* Ações de capa */}
        <div className="flex flex-wrap gap-2">
          <input
            ref={fileRef}
            type="file"
            accept="image/png,image/jpeg,image/webp"
            onChange={handleCoverFile}
            className="hidden"
          />
          <button
            onClick={() => fileRef.current?.click()}
            className="flex min-w-[110px] flex-1 items-center justify-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2 py-1.5 text-[11px] font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
          >
            <ImagePlus className="h-3.5 w-3.5" />
            Definir capa
          </button>
          {(effectiveCover || document.hasCover) && (
            <button
              onClick={() => onUpdateCover(document.id, '')}
              className="rounded-lg border border-surface-border bg-surface-card px-2 py-1.5 text-[11px] font-medium text-ink-muted transition hover:bg-warn-soft hover:text-warn"
              title="Remover capa"
            >
              Remover
            </button>
          )}
          {document.zone === 'public' && (
            <button
              onClick={() => void handleFetchOnlineMeta()}
              disabled={metaLoading}
              className="flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2 py-1.5 text-[11px] font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary disabled:opacity-50"
              title="Buscar capa e informações do livro na internet (Open Library / Google Books)"
            >
              <Globe className="h-3.5 w-3.5" />
              {metaLoading ? 'Buscando...' : 'Buscar online'}
            </button>
          )}
        </div>

        {metaMsg && (
          <p className="text-center text-[11px] text-ink-muted">{metaMsg}</p>
        )}

        {document.conflict && !document.deletedAt && (
          <div className="rounded-xl border border-warn/30 bg-warn-soft p-3 text-xs text-warn">
            <div className="flex items-center gap-1.5 font-semibold">
              <AlertTriangle className="h-3.5 w-3.5" />
              Conflito detectado ({document.conflict})
            </div>
            <p className="mt-1 text-ink-secondary">
              Duas versões divergiram offline. Ambas estão preservadas até você escolher qual manter.
            </p>
            <button
              onClick={() => onOpenConflict(document.id)}
              className="mt-2.5 w-full rounded-lg bg-warn px-2.5 py-1.5 text-xs font-semibold text-white transition hover:opacity-90"
            >
              Comparar e resolver
            </button>
          </div>
        )}

        {/* Resumo inteligente (Boleto / Nota Fiscal / Livro / Doc) */}
        <div className="space-y-2 rounded-xl border border-surface-border bg-surface-card p-3">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
              Resumo inteligente
            </span>
            <span className="rounded bg-accent-soft px-1.5 py-0.5 text-[10px] font-semibold text-accent">
              {smartSummary.docType}
            </span>
          </div>

          {(smartSummary.amount || smartSummary.dueDate || smartSummary.issueDate) && (
            <div className="grid grid-cols-2 gap-1.5 pt-1 text-[11px]">
              {smartSummary.amount && (
                <div className="rounded-lg border border-surface-border bg-surface-bg px-2 py-1.5">
                  <div className="text-[10px] text-ink-muted">Valor</div>
                  <div className="font-semibold text-ink-primary">{smartSummary.amount}</div>
                </div>
              )}
              {smartSummary.dueDate && (
                <div className="rounded-lg border border-surface-border bg-surface-bg px-2 py-1.5">
                  <div className="text-[10px] text-ink-muted">Vencimento</div>
                  <div className="font-semibold text-ink-primary">{smartSummary.dueDate}</div>
                </div>
              )}
              {smartSummary.issueDate && (
                <div className="rounded-lg border border-surface-border bg-surface-bg px-2 py-1.5">
                  <div className="text-[10px] text-ink-muted">Emissão</div>
                  <div className="font-semibold text-ink-primary">{smartSummary.issueDate}</div>
                </div>
              )}
            </div>
          )}

          {onlineMeta && (
            <div className="space-y-2 rounded-lg border border-accent/25 bg-accent-soft/20 p-2.5 text-[11px]">
              {onlineMeta.author && (
                <div>
                  <span className="text-ink-muted">Escritor: </span>
                  <span className="font-semibold text-ink-primary">{onlineMeta.author}</span>
                </div>
              )}

              <div className="grid grid-cols-2 gap-1.5">
                {onlineMeta.year && (
                  <div className="rounded border border-surface-border/70 bg-surface-bg/70 px-2 py-1">
                    <div className="text-[10px] text-ink-muted">Ano</div>
                    <div className="font-semibold text-ink-primary">{onlineMeta.year}</div>
                  </div>
                )}
                {onlineMeta.pageCount && (
                  <div className="rounded border border-surface-border/70 bg-surface-bg/70 px-2 py-1">
                    <div className="text-[10px] text-ink-muted">Páginas</div>
                    <div className="font-semibold text-ink-primary">{onlineMeta.pageCount}</div>
                  </div>
                )}
                {onlineMeta.language && (
                  <div className="rounded border border-surface-border/70 bg-surface-bg/70 px-2 py-1">
                    <div className="text-[10px] text-ink-muted">Idioma</div>
                    <div className="font-semibold text-ink-primary">{onlineMeta.language}</div>
                  </div>
                )}
                {onlineMeta.rating !== undefined && (
                  <div className="rounded border border-surface-border/70 bg-surface-bg/70 px-2 py-1">
                    <div className="text-[10px] text-ink-muted">Avaliação</div>
                    <div className="font-semibold text-ink-primary">★ {onlineMeta.rating.toFixed(1)}</div>
                  </div>
                )}
              </div>

              {onlineMeta.categories && onlineMeta.categories.length > 0 && (
                <div className="flex flex-wrap gap-1 pt-0.5">
                  {onlineMeta.categories.map((cat) => (
                    <span
                      key={cat}
                      className="rounded-full border border-accent/30 bg-accent-soft/60 px-2 py-0.5 text-[10px] font-medium text-accent"
                    >
                      {cat}
                    </span>
                  ))}
                </div>
              )}

              {(onlineMeta.publisher || onlineMeta.isbn) && (
                <div className="space-y-0.5 text-[10px] text-ink-muted">
                  {onlineMeta.publisher && <div>Editora: {onlineMeta.publisher}</div>}
                  {onlineMeta.isbn && <div className="font-mono">ISBN: {onlineMeta.isbn}</div>}
                </div>
              )}

              {onlineMeta.description && (
                <div className="border-t border-surface-border/60 pt-1.5">
                  <div className="mb-0.5 text-[10px] font-semibold uppercase tracking-wider text-ink-muted">
                    Resumo
                  </div>
                  <p className="leading-relaxed text-ink-secondary">
                    {onlineMeta.description}
                  </p>
                </div>
              )}
            </div>
          )}

          {smartSummary.snippet && !onlineMeta?.description && (
            <p className="whitespace-pre-line text-xs leading-relaxed text-ink-secondary">
              {smartSummary.snippet}
            </p>
          )}
        </div>

        <dl className="space-y-2 text-xs">
          <div className="flex justify-between">
            <dt className="text-ink-muted">Tamanho</dt>
            <dd className="font-medium text-ink-primary">{formatBytes(document.sizeBytes)}</dd>
          </div>
          <div className="flex justify-between">
            <dt className="text-ink-muted">Atualizado</dt>
            <dd className="font-medium text-ink-primary">{document.updatedAt}</dd>
          </div>
          <div className="flex justify-between">
            <dt className="text-ink-muted">Página / Progresso</dt>
            <dd className="font-medium text-ink-primary">
              {document.currentPage && document.totalPages
                ? `pág. ${document.currentPage}/${document.totalPages} (${document.readingPercent}%)`
                : `${document.readingPercent}%`}
            </dd>
          </div>
          <div className="flex justify-between">
            <dt className="text-ink-muted">Offline</dt>
            <dd className="font-medium text-ink-primary">
              {document.downloaded ? 'Baixado localmente' : 'Somente metadados'}
            </dd>
          </div>
        </dl>
      </div>

      <div className="space-y-2 border-t border-surface-border p-4">
        {document.deletedAt ? (
          <>
            <button
              onClick={() => onRestore(document.id)}
              className="flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 text-sm font-medium text-accent-ink transition hover:opacity-90"
            >
              <RotateCcw className="h-4 w-4" />
              Restaurar item
            </button>
            <button
              onClick={() => onDelete(document.id)}
              className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-warn/30 bg-warn-soft px-2.5 py-1.5 text-xs font-medium text-warn transition hover:opacity-90"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Excluir permanentemente
            </button>
          </>
        ) : (
          <>
            <button
              onClick={() => onOpenReader(document.id)}
              className="flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 text-sm font-medium text-accent-ink transition hover:opacity-90"
            >
              <BookOpen className="h-4 w-4" />
              Abrir documento
            </button>
            {isTauriRuntime() && document.zone === 'public' && (
              <button
                onClick={() => {
                  setMetaMsg(null);
                  void invokeCommand<string>('open_in_external_viewer', {
                    fileId: document.id,
                    page: document.currentPage ?? null,
                    percent: document.readingPercent ?? null,
                  })
                    .then((msg) => setMetaMsg(msg))
                    .catch((err) =>
                      setMetaMsg(
                        typeof err === 'string'
                          ? err
                          : 'Falha ao abrir em visualizador externo.',
                      ),
                    );
                }}
                className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                Abrir em visualizador externo
              </button>
            )}
            <div className="flex gap-2">
              <button
                onClick={() => onToggleFavorite(document.id)}
                className="flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              >
                <Star className={`h-3.5 w-3.5 ${document.favorite ? 'fill-vault text-vault' : ''}`} />
                {document.favorite ? 'Favorito' : 'Favoritar'}
              </button>
              <button
                onClick={() => onDelete(document.id)}
                title="Mover para a Lixeira"
                aria-label="Mover para a Lixeira"
                className="flex items-center justify-center rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs text-ink-muted transition hover:bg-warn-soft hover:text-warn"
              >
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            </div>
          </>
        )}
      </div>
    </aside>
    </>
  );
});
