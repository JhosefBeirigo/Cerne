/**
 * Limpa nomes sujos de arquivos e livros baixados da internet
 * (ex.: "(z-lib.org)", "Anna's Archive", "[epub]", "_", "(1)", hashes, espaços duplos)
 * e formata livros no padrão **"Nome da Obra — Escritor"**.
 */
const NOISE_PATTERNS: RegExp[] = [
  /\((?:z-?lib(?:rary)?|libgen|pdfdrive|b-?ok|annas?['’]?s?\s*archive)[^)]*\)/gi,
  /\[(?:z-?lib(?:rary)?|libgen|pdfdrive|b-?ok|annas?['’]?s?\s*archive|epub|pdf|mobi|azw3|kindle|ebook)[^\]]*\]/gi,
  /\s*[-_]\s*(?:z-?lib(?:rary)?\.org|pdfdrive\.com|annas?[-_\s]*archive|libgen\.[a-z]+)\b/gi,
  /\s*\(\d{1,2}\)\s*$/g,
  /\s*-\s*c[óo]pia(\s*\(\d+\))?\s*$/gi,
  /\s*--\s*[0-9a-f]{16,}\b/gi,
  /\s*--\s*Anna[’']?s\s+Archive\b/gi,
  /\.(epub|pdf|mobi|azw3|docx|odt|xlsx|xls|ods|md|txt)$/i,
];

export function cleanBookTitle(rawTitle: string): string {
  let s = rawTitle.trim();
  if (!s) return s;

  for (const re of NOISE_PATTERNS) {
    s = s.replace(re, ' ');
  }

  s = s.replace(/_+/g, ' ');
  s = s.replace(/^[\s\-–—·,.;:]+|[\s\-–—·,.;:]+$/g, '');
  s = s.replace(/\s{2,}/g, ' ').trim();
  s = s.replace(/\(\s*\)|\[\s*\]/g, '').replace(/\s{2,}/g, ' ').trim();

  return s || rawTitle.trim();
}

export function formatBookDisplayName(title: string, author?: string | null): string {
  const cleanTitle = cleanBookTitle(title);
  const cleanAuthor = author
    ? author.replace(/\s+/g, ' ').replace(/^[\s\-–—]+|[\s\-–—]+$/g, '').trim()
    : '';
  if (!cleanAuthor) return cleanTitle;
  // Evita duplicar o nome do autor se já estiver no título
  if (cleanTitle.toLowerCase().includes(cleanAuthor.toLowerCase())) {
    return cleanTitle;
  }
  return `${cleanTitle} — ${cleanAuthor}`;
}

/**
 * Lê título (`dc:title`) e autor (`dc:creator`) diretamente do OPF de um EPUB (100% offline).
 */
export async function extractEpubTitleAuthor(
  bytes: ArrayBuffer,
): Promise<{ title?: string; author?: string } | null> {
  try {
    const JSZipModule = await import('jszip');
    const JSZip =
      (JSZipModule as unknown as { default?: typeof JSZipModule }).default ?? JSZipModule;
    const zip = await JSZip.loadAsync(bytes);

    let opfPath: string | null = null;
    const containerEntry = zip.file('META-INF/container.xml');
    if (containerEntry) {
      const containerXml = await containerEntry.async('string');
      const m = containerXml.match(/full-path\s*=\s*["']([^"']+)["']/i);
      if (m?.[1]) opfPath = m[1];
    }
    if (!opfPath) {
      const found = Object.keys(zip.files).find((k) => /\.opf$/i.test(k));
      if (found) opfPath = found;
    }
    if (!opfPath) return null;

    const opfEntry = zip.file(opfPath);
    if (!opfEntry) return null;
    const opfXml = await opfEntry.async('string');

    const parser = new DOMParser();
    const doc = parser.parseFromString(opfXml, 'application/xml');
    if (doc.getElementsByTagName('parsererror').length > 0) return null;

    const pick = (localName: string): string | undefined => {
      const all = doc.getElementsByTagName('*');
      for (let i = 0; i < all.length; i++) {
        const el = all[i];
        if ((el.localName ?? el.tagName).toLowerCase() === localName) {
          const val = el.textContent?.replace(/\s+/g, ' ').trim();
          if (val) return val;
        }
      }
      return undefined;
    };

    const title = pick('title');
    const author = pick('creator');
    if (!title && !author) return null;
    return { title, author };
  } catch {
    return null;
  }
}
