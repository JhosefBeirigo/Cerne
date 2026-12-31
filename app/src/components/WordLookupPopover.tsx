import { BookMarked, Copy, Languages, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { lookupOfflineWord, type OfflineLookupResult } from '../lib/offlineDict';

interface WordLookupPopoverProps {
  text: string | null;
  onClose: () => void;
  onSaveQuote: (quote: string, comment?: string) => void;
  onCopy: (text: string) => void;
  themeColors: {
    bg: string;
    panel: string;
    text: string;
    muted: string;
    border: string;
  };
}

export function WordLookupPopover({
  text,
  onClose,
  onSaveQuote,
  onCopy,
  themeColors: t,
}: WordLookupPopoverProps) {
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<OfflineLookupResult | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [retryTick, setRetryTick] = useState(0);
  const [quoteComment, setQuoteComment] = useState('');

  useEffect(() => {
    setQuoteComment('');
  }, [text]);

  useEffect(() => {
    if (!text) {
      setResult(null);
      setLoadError(false);
      return;
    }
    let cancelled = false;
    const isShort = text.trim().split(/\s+/).length <= 16;
    if (!isShort) {
      setResult(null);
      setLoading(false);
      setLoadError(false);
      return;
    }
    setLoading(true);
    setLoadError(false);
    void lookupOfflineWord(text)
      .then((res) => {
        if (!cancelled) {
          setResult(res);
          setLoading(false);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setResult(null);
          setLoadError(true);
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [text, retryTick]);

  if (!text) return null;
  const trimmed = text.trim();
  const isLongQuote = trimmed.split(/\s+/).length > 16;

  return (
    <div
      data-cerne-popover="true"
      className="fixed inset-x-3 bottom-16 z-40 mx-auto max-w-md rounded-2xl border p-3.5 shadow-2xl sm:bottom-14"
      style={{
        backgroundColor: t.panel,
        borderColor: t.border,
        color: t.text,
      }}
      onClick={(e) => e.stopPropagation()}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Languages className="h-4 w-4 shrink-0 text-accent" />
          <span className="truncate text-sm font-semibold">{trimmed}</span>
        </div>
        <button
          type="button"
          onClick={onClose}
          className="rounded-md p-1 opacity-70 transition hover:opacity-100"
          aria-label="Fechar dicionário"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {!isLongQuote && (
        <div className="mt-2 min-h-[32px] text-xs leading-relaxed">
          {loading ? (
            <span style={{ color: t.muted }}>Consultando dicionário offline…</span>
          ) : result ? (
            <div className="max-h-48 space-y-2 overflow-y-auto pr-1">
              {result.definition && (
                <div>
                  <span className="mr-1.5 rounded bg-accent/15 px-1.5 py-0.5 text-[10px] font-semibold text-accent">
                    Definição
                  </span>
                  <span>{result.definition.text}</span>
                  {result.definition.key !== result.word && (
                    <span className="ml-1.5 text-[10px]" style={{ color: t.muted }}>
                      ({result.definition.key})
                    </span>
                  )}
                </div>
              )}
              {result.translation && result.direction && (
                <div
                  className={result.definition ? 'border-t pt-1.5 text-[11px]' : ''}
                  style={result.definition ? { borderColor: t.border } : undefined}
                >
                  <span className="mr-1.5 rounded bg-accent/15 px-1.5 py-0.5 text-[10px] font-semibold text-accent">
                    {result.direction}
                  </span>
                  <span>{result.translation}</span>
                  {result.matchedKey && result.matchedKey !== result.word && (
                    <span className="ml-1.5 text-[10px]" style={{ color: t.muted }}>
                      (raiz: {result.matchedKey})
                    </span>
                  )}
                </div>
              )}
              {result.secondary && (
                <div className="border-t pt-1 text-[11px]" style={{ borderColor: t.border }}>
                  <span className="mr-1.5 rounded px-1 py-0.5 text-[10px] font-semibold opacity-75">
                    {result.secondary.direction}
                  </span>
                  <span style={{ color: t.muted }}>{result.secondary.text}</span>
                </div>
              )}
            </div>
          ) : loadError ? (
            <div className="flex items-center justify-between gap-2">
              <span style={{ color: t.muted }}>
                Falha ao carregar o dicionário offline.
              </span>
              <button
                type="button"
                onClick={() => setRetryTick((n) => n + 1)}
                className="shrink-0 rounded-md border px-2 py-0.5 text-[11px] font-medium text-accent transition hover:opacity-80"
                style={{ borderColor: t.border }}
              >
                Tentar novamente
              </button>
            </div>
          ) : (
            <span style={{ color: t.muted }}>
              Não encontrado no dicionário offline (Wikcionário PT + FreeDict EN↔PT). Você ainda
              pode salvar como citação ou copiar.
            </span>
          )}
        </div>
      )}

      <div
        className="mt-3 space-y-2 border-t pt-2.5"
        style={{ borderColor: t.border }}
      >
        <input
          type="text"
          value={quoteComment}
          onChange={(e) => setQuoteComment(e.target.value)}
          placeholder="Comentário opcional na citação..."
          maxLength={240}
          className="w-full rounded-lg border bg-transparent px-2.5 py-1.5 text-xs outline-none focus:border-accent"
          style={{ borderColor: t.border, color: t.text }}
        />
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => onSaveQuote(trimmed, quoteComment.trim() || undefined)}
            className="flex flex-1 items-center justify-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
          >
            <BookMarked className="h-3.5 w-3.5" />
            Salvar citação
          </button>
          <button
            type="button"
            onClick={() => onCopy(trimmed)}
            className="flex items-center justify-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium transition hover:opacity-85"
            style={{ borderColor: t.border }}
          >
            <Copy className="h-3.5 w-3.5" />
            Copiar
          </button>
        </div>
      </div>
    </div>
  );
}
