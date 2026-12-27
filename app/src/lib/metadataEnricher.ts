export interface SmartDocSummary {
  docType: 'Boleto' | 'Nota Fiscal' | 'Contrato' | 'Relatório' | 'Livro' | 'Documento';
  amount?: string;
  dueDate?: string;
  issueDate?: string;
  snippet?: string;
}

export interface OnlineBookMetadata {
  title?: string;
  author?: string;
  year?: string;
  pageCount?: number;
  publisher?: string;
  description?: string;
  coverUrl?: string;
  source: 'Open Library' | 'Google Books';
}

/**
 * Analisa o texto/título local de um documento (sem enviar nada para fora)
 * e extrai informações úteis para o painel de detalhes:
 * tipo (Boleto, Nota Fiscal, Contrato, etc.), valor (R$), vencimento e resumo.
 */
export function extractSmartDocSummary(
  title: string,
  excerpt: string | undefined,
  format: string,
): SmartDocSummary {
  const combined = `${title}\n${excerpt ?? ''}`;
  const lower = combined.toLowerCase();

  let docType: SmartDocSummary['docType'] = 'Documento';
  if (format === 'EPUB') {
    docType = 'Livro';
  } else if (/\bboleto\b|linha digit[áa]vel|cedente|nosso n[úu]mero|c[óo]digo de barras/i.test(lower)) {
    docType = 'Boleto';
  } else if (/nota fiscal|\bnf-?e\b|\bdanfe\b|\bcnf\b|chave de acesso|cnpj.*emitente/i.test(lower)) {
    docType = 'Nota Fiscal';
  } else if (/\bcontrato\b|cl[áa]usula|contratante|contratad[ao]/i.test(lower)) {
    docType = 'Contrato';
  } else if (/relat[óo]rio|balan[çc]o|demonstrativo|indicadores/i.test(lower)) {
    docType = 'Relatório';
  }

  // Valor monetário brasileiro (ex.: R$ 1.234,56)
  const moneyMatch = combined.match(/R\$\s*\d{1,3}(?:\.\d{3})*(?:,\d{2})/i);
  const amount = moneyMatch ? moneyMatch[0].replace(/\s+/g, ' ').trim() : undefined;

  // Vencimento
  const dueMatch = combined.match(
    /venc(?:imento|\.?)\s*[:\-]?\s*(\d{2}\/\d{2}\/\d{4})/i,
  );
  const dueDate = dueMatch?.[1];

  // Emissão / data
  const issueMatch = combined.match(
    /emiss[ãa]o\s*[:\-]?\s*(\d{2}\/\d{2}\/\d{4})/i,
  );
  const issueDate = issueMatch?.[1];

  const cleanSnippet = (excerpt ?? '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 260);

  return {
    docType,
    amount,
    dueDate,
    issueDate,
    snippet: cleanSnippet || undefined,
  };
}

/**
 * Busca metadados e capa de livros sob demanda (acionado explicitamente pelo usuário).
 * Usa APIs públicas gratuitas sem chave: Open Library (primária) e Google Books (fallback).
 */
export async function fetchBookMetadataOnline(
  rawTitle: string,
  rawAuthor?: string,
): Promise<OnlineBookMetadata | null> {
  const cleanTitle = rawTitle
    .replace(/\.(epub|pdf|mobi|azw3)$/i, '')
    .replace(/[_]+/g, ' ')
    .replace(/\([^)]*\)/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  if (!cleanTitle) return null;

  // 1) Open Library
  try {
    const q = new URLSearchParams({ title: cleanTitle, limit: '3' });
    if (rawAuthor?.trim()) q.set('author', rawAuthor.trim());
    const res = await fetch(`https://openlibrary.org/search.json?${q.toString()}`);
    if (res.ok) {
      const json = (await res.json()) as {
        docs?: Array<{
          title?: string;
          author_name?: string[];
          first_publish_year?: number;
          number_of_pages_median?: number;
          publisher?: string[];
          cover_i?: number;
          first_sentence?: string[];
        }>;
      };
      const best = json.docs?.[0];
      if (best) {
        return {
          title: best.title,
          author: best.author_name?.[0],
          year: best.first_publish_year ? String(best.first_publish_year) : undefined,
          pageCount: best.number_of_pages_median,
          publisher: best.publisher?.[0],
          description: best.first_sentence?.[0],
          coverUrl: best.cover_i
            ? `https://covers.openlibrary.org/b/id/${best.cover_i}-M.jpg`
            : undefined,
          source: 'Open Library',
        };
      }
    }
  } catch {
    // Fallback para Google Books
  }

  // 2) Google Books fallback
  try {
    const query = rawAuthor?.trim()
      ? `intitle:${cleanTitle}+inauthor:${rawAuthor.trim()}`
      : cleanTitle;
    const res = await fetch(
      `https://www.googleapis.com/books/v1/volumes?q=${encodeURIComponent(query)}&maxResults=3`,
    );
    if (res.ok) {
      const json = (await res.json()) as {
        items?: Array<{
          volumeInfo?: {
            title?: string;
            authors?: string[];
            publishedDate?: string;
            pageCount?: number;
            publisher?: string;
            description?: string;
            imageLinks?: { thumbnail?: string; smallThumbnail?: string };
          };
        }>;
      };
      const info = json.items?.[0]?.volumeInfo;
      if (info) {
        const rawCover = info.imageLinks?.thumbnail ?? info.imageLinks?.smallThumbnail;
        return {
          title: info.title,
          author: info.authors?.[0],
          year: info.publishedDate?.slice(0, 4),
          pageCount: info.pageCount,
          publisher: info.publisher,
          description: info.description?.slice(0, 400),
          coverUrl: rawCover ? rawCover.replace(/^http:\/\//i, 'https://') : undefined,
          source: 'Google Books',
        };
      }
    }
  } catch {
    // Sem rede ou bloqueado
  }

  return null;
}
