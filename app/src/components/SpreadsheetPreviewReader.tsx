import { useEffect, useState } from 'react';

interface SpreadsheetPreviewReaderProps {
  data: ArrayBuffer;
  filename?: string;
  textColor: string;
  borderColor: string;
}

const MAX_PREVIEW_ROWS = 100;
const MAX_PREVIEW_COLS = 16;

interface SheetSummary {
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
    return Number.isInteger(val) ? String(val) : val.toLocaleString('pt-BR', { maximumFractionDigits: 4 });
  }
  return String(val).trim();
}

export default function SpreadsheetPreviewReader({
  data,
  filename,
  textColor,
  borderColor,
}: SpreadsheetPreviewReaderProps) {
  const [summary, setSummary] = useState<SheetSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setSummary(null);

    void (async () => {
      try {
        const lower = (filename ?? '').toLowerCase();
        if (lower.endsWith('.xls') && !lower.endsWith('.xlsx')) {
          if (!cancelled) {
            setError('Pré-visualização nativa suporta .xlsx diretamente. Para .xls antigo, abra em um editor de planilhas ou converta para .xlsx.');
            setLoading(false);
          }
          return;
        }
        const readXlsxFile = (await import('read-excel-file/browser')).default;
        const blob = new Blob([data.slice(0)], {
          type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
        });
        const sheets = await readXlsxFile(blob);
        if (cancelled) return;

        const firstSheet = Array.isArray(sheets) && sheets.length > 0 ? sheets[0] : null;
        const rawRows = (firstSheet?.data ?? []) as unknown[][];
        if (rawRows.length === 0) {
          setSummary({ totalRows: 0, totalCols: 0, headers: [], rows: [] });
          setLoading(false);
          return;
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

        setSummary({ totalRows, totalCols, headers, rows: bodyRows });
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

  if (!summary || summary.totalRows === 0) {
    return <div className="py-16 text-center text-xs opacity-60">Planilha vazia.</div>;
  }

  return (
    <div className="space-y-3" style={{ color: textColor }}>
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
      </div>

      {/* Tabela somente-leitura */}
      <div className="overflow-x-auto rounded-xl border" style={{ borderColor }}>
        <table className="w-full border-collapse text-left text-xs">
          <thead>
            <tr style={{ backgroundColor: 'rgba(128,128,128,0.09)' }}>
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
    </div>
  );
}
