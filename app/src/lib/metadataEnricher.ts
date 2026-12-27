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
  language?: string;
  isbn?: string;
  rating?: number;
  categories?: string[];
  description?: string;
  coverUrl?: string;
  source: 'Open Library' | 'Google Books';
}

const LATIN_TEXT_RE = /^[A-Za-zÀ-ÖØ-öø-ÿ0-9\s.,;:'"!?()\-&/]+$/;

function isLatinFriendly(s: string): boolean {
  const trimmed = s.trim();
  if (!trimmed) return false;
  return LATIN_TEXT_RE.test(trimmed);
}

function pickLatinAuthor(authors: string[] | undefined): string | undefined {
  if (!authors || authors.length === 0) return undefined;
  const latin = authors.find((a) => isLatinFriendly(a));
  return latin ?? authors[0];
}

function cleanCategories(raw: string[] | undefined): string[] | undefined {
  if (!raw || raw.length === 0) return undefined;
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of raw) {
    const clean = item.replace(/\s+/g, ' ').trim();
    if (!clean || clean.length < 3 || clean.length > 36) continue;
    if (!isLatinFriendly(clean)) continue;
    // Ignora códigos internos de biblioteca (ex.: "Accessible book", "Protected DAISY", "NYT:...")
    if (/^(accessible book|protected daisy|in library|lending library|nyt:|overdrive|large type)/i.test(clean)) {
      continue;
    }
    const key = clean.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(clean);
    if (out.length >= 4) break;
  }
  return out.length > 0 ? out : undefined;
}

function formatLanguageLabel(code: string | undefined): string | undefined {
  if (!code) return undefined;
  const c = code.toLowerCase();
  if (c === 'pt' || c === 'por' || c.startsWith('pt-')) return 'Português';
  if (c === 'en' || c === 'eng' || c.startsWith('en-')) return 'Inglês';
  if (c === 'es' || c === 'spa' || c.startsWith('es-')) return 'Espanhol';
  if (c === 'fr' || c === 'fre' || c === 'fra') return 'Francês';
  if (c === 'ru' || c === 'rus') return 'Russo';
  if (c === 'de' || c === 'ger' || c === 'deu') return 'Alemão';
  if (c === 'it' || c === 'ita') return 'Italiano';
  return code.toUpperCase();
}

function stripHtml(raw: string): string {
  return raw
    .replace(/<[^>]+>/g, ' ')
    .replace(/&nbsp;/gi, ' ')
    .replace(/&amp;/gi, '&')
    .replace(/&quot;/gi, '"')
    .replace(/&#39;/gi, "'")
    .replace(/\s+/g, ' ')
    .trim();
}

function truncateSummary(text: string | undefined, maxLen = 420): string | undefined {
  if (!text) return undefined;
  const clean = stripHtml(text);
  if (!clean) return undefined;
  if (clean.length <= maxLen) return clean;
  const cut = clean.slice(0, maxLen);
  const lastSpace = cut.lastIndexOf(' ');
  return `${(lastSpace > maxLen * 0.6 ? cut.slice(0, lastSpace) : cut).trim()}…`;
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

  const moneyMatch = combined.match(/R\$\s*\d{1,3}(?:\.\d{3})*(?:,\d{2})/i);
  const amount = moneyMatch ? moneyMatch[0].replace(/\s+/g, ' ').trim() : undefined;

  const dueMatch = combined.match(
    /venc(?:imento|\.?)\s*[:\-]?\s*(\d{2}\/\d{2}\/\d{4})/i,
  );
  const dueDate = dueMatch?.[1];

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
 * Busca metadados completos e capa de livros sob demanda (acionado pelo usuário).
 * Prioriza resultados em **português** (Google Books `langRestrict=pt`) para sinopse,
 * categorias e autor em alfabeto latino, usando Open Library como complemento/fallback.
 */
export async function fetchBookMetadataOnline(
  rawTitle: string,
  rawAuthor?: string,
): Promise<OnlineBookMetadata | null> {
  const cleanTitle = rawTitle
    .replace(/\.(epub|pdf|mobi|azw3)$/i, '')
    .replace(/[_]+/g, ' ')
    .replace(/\([^)]*\)/g, ' ')
    .replace(/\s*[-–—]\s*.*$/, (m) => (m.length > 20 ? '' : m))
    .replace(/\s+/g, ' ')
    .trim();

  if (!cleanTitle) return null;

  let merged: OnlineBookMetadata | null = null;

  // 1) Google Books em português primeiro (sinopse, categorias, páginas e autor em alfabeto latino)
  try {
    const query = rawAuthor?.trim()
      ? `intitle:${cleanTitle}+inauthor:${rawAuthor.trim()}`
      : cleanTitle;
    const res = await fetch(
      `https://www.googleapis.com/books/v1/volumes?q=${encodeURIComponent(query)}&langRestrict=pt&maxResults=5`,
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
            language?: string;
            averageRating?: number;
            categories?: string[];
            description?: string;
            industryIdentifiers?: Array<{ type?: string; identifier?: string }>;
            imageLinks?: { thumbnail?: string; smallThumbnail?: string };
          };
        }>;
      };
      const best =
        json.items?.find((i) => i.volumeInfo?.description && i.volumeInfo?.pageCount)
          ?.volumeInfo ?? json.items?.[0]?.volumeInfo;
      if (best) {
        const rawCover = best.imageLinks?.thumbnail ?? best.imageLinks?.smallThumbnail;
        const isbn =
          best.industryIdentifiers?.find((x) => x.type === 'ISBN_13')?.identifier ??
          best.industryIdentifiers?.find((x) => x.type === 'ISBN_10')?.identifier;
        merged = {
          title: best.title,
          author: pickLatinAuthor(best.authors),
          year: best.publishedDate?.slice(0, 4),
          pageCount: best.pageCount,
          publisher: best.publisher,
          language: formatLanguageLabel(best.language),
          isbn,
          rating: best.averageRating,
          categories: cleanCategories(best.categories),
          description: truncateSummary(best.description),
          coverUrl: rawCover ? rawCover.replace(/^http:\/\//i, 'https://') : undefined,
          source: 'Google Books',
        };
      }
    }
  } catch {
    // Segue para Open Library
  }

  // 2) Open Library (fallback ou complemento para ano original, páginas, categorias, sinopse e capa)
  if (!merged || !merged.description || !merged.pageCount || !merged.categories || !merged.coverUrl) {
    try {
      const q = new URLSearchParams({ title: cleanTitle, limit: '5' });
      if (rawAuthor?.trim()) q.set('author', rawAuthor.trim());
      const res = await fetch(`https://openlibrary.org/search.json?${q.toString()}`);
      if (res.ok) {
        const json = (await res.json()) as {
          docs?: Array<{
            key?: string;
            title?: string;
            author_name?: string[];
            first_publish_year?: number;
            number_of_pages_median?: number;
            publisher?: string[];
            language?: string[];
            isbn?: string[];
            ratings_average?: number;
            subject?: string[];
            cover_i?: number;
            first_sentence?: string[];
          }>;
        };
        const best = json.docs?.[0];
        if (best) {
          let workDescription = best.first_sentence?.[0];
          // Se ainda não temos sinopse, consulta /works/<id>.json para descrição completa
          if ((!merged?.description && !workDescription) && best.key?.startsWith('/works/')) {
            try {
              const workRes = await fetch(`https://openlibrary.org${best.key}.json`);
              if (workRes.ok) {
                const workJson = (await workRes.json()) as {
                  description?: string | { value?: string };
                };
                if (typeof workJson.description === 'string') {
                  workDescription = workJson.description;
                } else if (typeof workJson.description?.value === 'string') {
                  workDescription = workJson.description.value;
                }
              }
            } catch {
              // ignore
            }
          }

          const olCover = best.cover_i
            ? `https://covers.openlibrary.org/b/id/${best.cover_i}-M.jpg`
            : undefined;
          const olAuthor = pickLatinAuthor(best.author_name);
          const olCategories = cleanCategories(best.subject);
          const olYear = best.first_publish_year ? String(best.first_publish_year) : undefined;
          const olIsbn = best.isbn?.find((s) => s.length === 13) ?? best.isbn?.[0];
          const olLang = formatLanguageLabel(best.language?.[0]);

          if (!merged) {
            merged = {
              title: best.title,
              author: olAuthor,
              year: olYear,
              pageCount: best.number_of_pages_median,
              publisher: best.publisher?.[0],
              language: olLang,
              isbn: olIsbn,
              rating:
                typeof best.ratings_average === 'number'
                  ? Math.round(best.ratings_average * 10) / 10
                  : undefined,
              categories: olCategories,
              description: truncateSummary(workDescription),
              coverUrl: olCover,
              source: 'Open Library',
            };
          } else {
            merged = {
              ...merged,
              author:
                merged.author && isLatinFriendly(merged.author)
                  ? merged.author
                  : olAuthor ?? merged.author,
              year: merged.year ?? olYear,
              pageCount: merged.pageCount ?? best.number_of_pages_median,
              publisher: merged.publisher ?? best.publisher?.[0],
              language: merged.language ?? olLang,
              isbn: merged.isbn ?? olIsbn,
              rating:
                merged.rating ??
                (typeof best.ratings_average === 'number'
                  ? Math.round(best.ratings_average * 10) / 10
                  : undefined),
              categories: merged.categories ?? olCategories,
              description: merged.description ?? truncateSummary(workDescription),
              coverUrl: merged.coverUrl ?? olCover,
            };
          }
        }
      }
    } catch {
      // ignore
    }
  }

  return merged;
}

/**
 * Baixa uma capa remota permitida (Open Library / Google Books) e converte para
 * `data:image/jpeg;base64,...` compatível com `save_cover` (persistência offline).
 */
export async function fetchCoverAsDataUrl(coverUrl: string): Promise<string | null> {
  if (!/^https:\/\/(covers\.openlibrary\.org|books\.google\.com|books\.googleusercontent\.com)\//i.test(coverUrl)) {
    return null;
  }
  try {
    const res = await fetch(coverUrl);
    if (!res.ok) return null;
    const blob = await res.blob();
    if (!blob.type.startsWith('image/') || blob.size === 0 || blob.size > 4 * 1024 * 1024) {
      return null;
    }
    const objUrl = URL.createObjectURL(blob);
    try {
      const img = new Image();
      await new Promise<void>((resolve, reject) => {
        img.onload = () => resolve();
        img.onerror = () => reject(new Error('invalid image'));
        img.src = objUrl;
      });
      const maxW = 420;
      const scale = Math.min(1, maxW / Math.max(1, img.width));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(img.width * scale));
      canvas.height = Math.max(1, Math.round(img.height * scale));
      const ctx = canvas.getContext('2d');
      if (!ctx) return null;
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      const dataUrl = canvas.toDataURL('image/jpeg', 0.86);
      return dataUrl.length <= 2 * 1024 * 1024 ? dataUrl : null;
    } finally {
      URL.revokeObjectURL(objUrl);
    }
  } catch {
    return null;
  }
}
