/**
 * Limpa nomes sujos de arquivos e livros baixados da internet
 * (ex.: "(z-lib.org)", "Anna's Archive", "[epub]", "_", "(1)", hashes, espaços duplos).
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

  // Substitui underscores por espaços (mas preserva hífens entre palavras)
  s = s.replace(/_+/g, ' ');
  // Remove traços/pontuações sobrando nas pontas
  s = s.replace(/^[\s\-–—·,.;:]+|[\s\-–—·,.;:]+$/g, '');
  // Normaliza múltiplos espaços
  s = s.replace(/\s{2,}/g, ' ').trim();

  // Remove parênteses vazios que possam ter sobrado
  s = s.replace(/\(\s*\)|\[\s*\]/g, '').replace(/\s{2,}/g, ' ').trim();

  return s || rawTitle.trim();
}
