/**
 * Dicionário de definições em português (Wikcionário / Kaikki.org, 73 mil+ verbetes)
 * + tradutor offline EN ↔ PT (FreeDict).
 * - No runtime Tauri (Desktop e Android): delega a consulta ao backend Rust (`lookup_offline_word`),
 *   com 0 MB no heap JavaScript e resposta em <1 ms.
 * - No modo navegador (`vite dev`): carrega os JSONs em `/dict/*.json` sob demanda.
 */

import { invokeCommand, isTauriRuntime } from './tauriBridge';

export interface OfflineLookupResult {
  word: string;
  matchedKey?: string;
  /** Definição monolíngue em português (Wikcionário offline). */
  definition?: {
    key: string;
    text: string;
  };
  /** Tradução bilíngue (FreeDict EN ↔ PT) ou tradução palavra a palavra para frases curtas. */
  direction?: 'EN → PT' | 'PT → EN' | 'FRASE';
  translation?: string;
  secondary?: { direction: 'EN → PT' | 'PT → EN'; text: string };
}

let ptDefCache: Record<string, string> | null = null;
let enPtCache: Record<string, string> | null = null;
let ptEnCache: Record<string, string> | null = null;
let loadingPromise: Promise<void> | null = null;

async function ensureLoaded(): Promise<void> {
  if (ptDefCache && enPtCache && ptEnCache) return;
  if (!loadingPromise) {
    loadingPromise = (async () => {
      try {
        const [defRes, enRes, ptRes] = await Promise.all([
          fetch('/dict/pt-def.json'),
          fetch('/dict/en-pt.json'),
          fetch('/dict/pt-en.json'),
        ]);
        ptDefCache = defRes.ok ? ((await defRes.json()) as Record<string, string>) : null;
        enPtCache = enRes.ok ? ((await enRes.json()) as Record<string, string>) : null;
        ptEnCache = ptRes.ok ? ((await ptRes.json()) as Record<string, string>) : null;
        if (!ptDefCache || !enPtCache || !ptEnCache) {
          loadingPromise = null;
          throw new Error('Falha ao carregar arquivos do dicionário offline.');
        }
      } catch (err) {
        loadingPromise = null;
        throw err instanceof Error ? err : new Error('Falha ao carregar dicionário offline.');
      }
    })();
  }
  await loadingPromise;
}

function normalizeWord(raw: string): string {
  return raw
    .trim()
    .toLowerCase()
    .replace(/^[“”"'`.,;:!?()[\]{}«»—–-]+/, '')
    .replace(/[“”"'`.,;:!?()[\]{}«»—–-]+$/, '');
}

function stripAccents(s: string): string {
  return s.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
}

function candidateStems(word: string): string[] {
  const list = [word];
  const noAcc = stripAccents(word);
  if (noAcc !== word) list.push(noAcc);

  // Inglês: plurais e flexões verbais comuns
  if (word.endsWith('ies') && word.length > 4) list.push(`${word.slice(0, -3)}y`);
  if (word.endsWith('ing') && word.length > 5) {
    list.push(word.slice(0, -3));
    list.push(`${word.slice(0, -3)}e`);
  }
  if (word.endsWith('ed') && word.length > 4) {
    list.push(word.slice(0, -2));
    list.push(word.slice(0, -1));
  }
  if (word.endsWith('es') && word.length > 4) list.push(word.slice(0, -2));
  if (word.endsWith('s') && word.length > 3) list.push(word.slice(0, -1));
  if (word.endsWith('ly') && word.length > 4) list.push(word.slice(0, -2));

  // Português: plurais, gênero e advérbios simples
  if (word.endsWith('ões') && word.length > 4) list.push(`${word.slice(0, -3)}ão`);
  if (word.endsWith('ais') && word.length > 4) list.push(`${word.slice(0, -3)}al`);
  if (word.endsWith('eis') && word.length > 4) list.push(`${word.slice(0, -3)}el`);
  if (word.endsWith('is') && word.length > 3) list.push(`${word.slice(0, -1)}l`);
  if (word.endsWith('a') && word.length > 4) list.push(`${word.slice(0, -1)}o`);
  if (word.endsWith('as') && word.length > 4) list.push(`${word.slice(0, -2)}o`);
  if (word.endsWith('os') && word.length > 4) list.push(word.slice(0, -1));
  if (word.endsWith('mente') && word.length > 7) list.push(word.slice(0, -5));

  // Ortografia PT-BR ↔ PT-PT comum (ex.: efêmero ↔ efémero)
  if (word.includes('ê')) list.push(word.replace(/ê/g, 'é'));
  if (word.includes('ô')) list.push(word.replace(/ô/g, 'ó'));

  return Array.from(new Set(list));
}

function findInDict(
  dict: Record<string, string>,
  word: string,
): { key: string; value: string } | null {
  for (const cand of candidateStems(word)) {
    const val = dict[cand];
    if (val) return { key: cand, value: val };
  }
  return null;
}

function findPtDefinition(
  dict: Record<string, string>,
  word: string,
): { key: string; text: string } | null {
  const hit = findInDict(dict, word);
  if (!hit) return null;
  let text = hit.value;
  let key = hit.key;
  // Segue redirecionamento de grafia PT-BR/PT-PT (ex.: "adj. ver efémero")
  const verMatch = text.match(/^(?:[a-zãõç.]+\s+)?ver\s+([^\s|,;]+)/i);
  if (verMatch) {
    const target = normalizeWord(verMatch[1]);
    const followed = dict[target];
    if (followed && !/^([a-zãõç.]+\s+)?ver\s+/i.test(followed)) {
      text = followed;
      key = target;
    }
  }
  return { key, text };
}

export async function lookupOfflineWord(rawInput: string): Promise<OfflineLookupResult | null> {
  const cleaned = normalizeWord(rawInput);
  if (!cleaned) return null;

  if (isTauriRuntime()) {
    return invokeCommand<OfflineLookupResult | null>('lookup_offline_word', {
      query: rawInput,
    });
  }

  await ensureLoaded();
  const ptDef = ptDefCache ?? {};
  const enPt = enPtCache ?? {};
  const ptEn = ptEnCache ?? {};

  const defHit = !cleaned.includes(' ') ? findPtDefinition(ptDef, cleaned) : null;
  const enHit = findInDict(enPt, cleaned);
  const ptHit = findInDict(ptEn, cleaned);

  if (defHit || enHit || ptHit) {
    const res: OfflineLookupResult = { word: cleaned };
    if (defHit) {
      res.definition = defHit;
    }
    if (ptHit && enHit) {
      res.matchedKey = ptHit.key;
      res.direction = 'PT → EN';
      res.translation = ptHit.value;
      res.secondary = { direction: 'EN → PT', text: enHit.value };
    } else if (enHit) {
      res.matchedKey = enHit.key;
      res.direction = 'EN → PT';
      res.translation = enHit.value;
    } else if (ptHit) {
      res.matchedKey = ptHit.key;
      res.direction = 'PT → EN';
      res.translation = ptHit.value;
    }
    return res;
  }

  // Frase curta: tenta tradução palavra a palavra offline
  const words = cleaned.split(/\s+/).filter(Boolean);
  if (words.length > 1 && words.length <= 16) {
    const mapped = words.map((w) => {
      const hitEn = findInDict(enPt, normalizeWord(w));
      if (hitEn) {
        return hitEn.value.split(';')[0].replace(/^[a-z]+:\s*/i, '').trim();
      }
      const hitPt = findInDict(ptEn, normalizeWord(w));
      if (hitPt) {
        return hitPt.value.split(';')[0].replace(/^[a-z]+:\s*/i, '').trim();
      }
      return w;
    });
    const joined = mapped.join(' ');
    if (joined !== cleaned) {
      return {
        word: cleaned,
        direction: 'FRASE',
        translation: joined,
      };
    }
  }

  return null;
}
