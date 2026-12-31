import { useEffect, useState } from 'react';

interface SpreadsheetPreviewReaderProps {
  data: ArrayBuffer;
  filename?: string;
  textColor: string;
  borderColor: string;
  panelColor?: string;
}

const MAX_PREVIEW_ROWS = 100;
const MAX_PREVIEW_COLS = 16;

interface SheetSummary {
  name: string;
  totalRows: number;
  totalCols: number;
  headers: string[];
  rows: string[][];
}

function cellToString(val: unknown): string {
  if (val === null || val === undefined) return '';
  if (val instanceof Date) {
    return val.toLocaleDateString('pt-BR');
  }
  if (typeof val === 'number') {
    return Number.isInteger(val)
      ? String(val)
      : val.toLocaleString('pt-BR', { maximumFractionDigits: 4 });
  }
  return String(val).trim();
}

function buildSummary(name: string, rawRows: unknown[][]): SheetSummary {
  if (rawRows.length === 0) {
    return { name, totalRows: 0, totalCols: 0, headers: [], rows: [] };
  }
  const totalRows = rawRows.length;
  const totalCols = rawRows.reduce((max, r) => Math.max(max, Array.isArray(r) ? r.length : 0), 0);
  const colCount = Math.min(totalCols, MAX_PREVIEW_COLS);
  const firstRow = Array.isArray(rawRows[0]) ? rawRows[0] : [];
  const headers = Array.from({ length: colCount }, (_, i) => {
    const text = cellToString(firstRow[i]);
    return text || `Col ${i + 1}`;
  });
  const bodyRows = rawRows.slice(1, 1 + MAX_PREVIEW_ROWS).map((row) =>
    Array.from({ length: colCount }, (_, i) =>
      cellToString(Array.isArray(row) ? row[i] : undefined),
    ),
  );
  return { name, totalRows, totalCols, headers, rows: bodyRows };
}

export default function SpreadsheetPreviewReader({
  data,
  filename,
  textColor,
  borderColor,
  panelColor,
}: SpreadsheetPreviewReaderProps) {
  const [sheets, setSheets] = useState<SheetSummary[]>([]);
  const [activeIndex, setActiveIndex] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setSheets([]);
    setActiveIndex(0);

    void (async () => {
      try {
        const lower = (filename ?? '').toLowerCase();
        if (lower.endsWith('.xls') && !lower.endsWith('.xlsx')) {
          if (!cancelled) {
            setError(
              'Pré-visualização nativa suporta .xlsx diretamente. Para .xls antigo, abra em um editor de planilhas ou converta para .xlsx.',
            );
            setLoading(false);
          }
          return;
        }
        if (lower.endsWith('.ods')) {
          if (!cancelled) {
            setError(
              'Pré-visualização direta suporta .xlsx. Para .ods, converta para .xlsx ou abra no LibreOffice Calc.',
            );
            setLoading(false);
          }
          return;
        }
        const readXlsxFile = (await import('read-excel-file/browser')).default;
        const blob = new Blob([data.slice(0)], {
          type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
        });
        const parsed = await readXlsxFile(blob);
        if (cancelled) return;

        const summaries = (Array.isArray(parsed) ? parsed : []).map((s, idx) =>
          buildSummary(
            typeof s?.sheet === 'string' && s.sheet.trim() ? s.sheet : `Aba ${idx + 1}`,
            (s?.data ?? []) as unknown[][],
          ),
        );
        setSheets(summaries);
        setLoading(false);
      } catch {
        if (!cancelled) {
          setError('Não foi possível ler esta planilha (.xlsx).');
          setLoading(false);
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [data, filename]);

  if (loading) {
    return <div className="py-16 text-center text-xs opacity-65">Lendo resumo da planilha...</div>;
  }

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-5 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  if (sheets.length === 0) {
    return <div className="py-16 text-center text-xs opacity-60">Planilha vazia.</div>;
  }

  const summary = sheets[Math.min(activeIndex, sheets.length - 1)];

  return (
    <div className="space-y-3" style={{ color: textColor }}>
      {/* Seletor de abas quando há múltiplas planilhas */}
      {sheets.length > 1 && (
        <div className="flex gap-1.5 overflow-x-auto pb-1">
          {sheets.map((s, i) => (
            <button
              key={`${s.name}-${i}`}
              type="button"
              onClick={() => setActiveIndex(i)}
              className={`shrink-0 rounded-lg border px-2.5 py-1 text-xs transition ${
                i === activeIndex ? 'font-semibold opacity-100' : 'opacity-65 hover:opacity-100'
              }`}
              style={{
                borderColor,
                backgroundColor: i === activeIndex ? 'rgba(128,128,128,0.16)' : 'transparent',
              }}
            >
              {s.name}
            </button>
          ))}
        </div>
      )}

      {/* Resumo compacto */}
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <span
          className="rounded-lg border px-2.5 py-1 font-medium"
          style={{ borderColor, backgroundColor: 'rgba(128,128,128,0.06)' }}
        >
          {summary.totalRows} linha(s)
        </span>
        <span
          className="rounded-lg border px-2.5 py-1 font-medium"
          style={{ borderColor, backgroundColor: 'rgba(128,128,128,0.06)' }}
        >
          {summary.totalCols} coluna(s)
        </span>
        {summary.totalRows - 1 > MAX_PREVIEW_ROWS && (
          <span className="text-[11px] opacity-65">
            Exibindo primeiras {MAX_PREVIEW_ROWS} linhas
          </span>
        )}
        {summary.totalCols > MAX_PREVIEW_COLS && (
          <span className="text-[11px] opacity-65">
            Exibindo primeiras {MAX_PREVIEW_COLS} colunas
          </span>
        )}
      </div>

      {summary.totalRows === 0 ? (
        <div className="rounded-xl border p-6 text-center text-xs opacity-60" style={{ borderColor }}>
          Aba vazia.
        </div>
      ) : (
        <div className="max-h-[70vh] overflow-auto rounded-xl border" style={{ borderColor }}>
          <table className="w-full border-collapse text-left text-xs">
            <thead
              className="sticky top-0 z-10"
              style={{ backgroundColor: panelColor ?? 'var(--panel)' }}
            >
              <tr>
                {summary.headers.map((h, i) => (
                  <th
                    key={i}
                    className="whitespace-nowrap border-b px-3 py-2 font-semibold"
                    style={{ borderColor }}
                  >
                    {h}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {summary.rows.map((row, ri) => (
                <tr key={ri} className="hover:bg-black/5">
                  {row.map((cell, ci) => (
                    <td
                      key={ci}
                      className="max-w-[220px] truncate whitespace-nowrap border-b px-3 py-1.5"
                      style={{ borderColor }}
                      title={cell}
                    >
                      {cell}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
