import type { DocFormat, FolderItem, LibraryDocument } from './cerneApi';

export type AutoRuleMatchField = 'format' | 'contains';

export interface AutoRule {
  id: string;
  enabled: boolean;
  field: AutoRuleMatchField;
  value: string;
  targetFolderId: string;
}

export const DEFAULT_AUTO_RULES: AutoRule[] = [
  { id: 'rule-epub', enabled: true, field: 'format', value: 'EPUB', targetFolderId: 'livros' },
  { id: 'rule-pdf', enabled: false, field: 'format', value: 'PDF', targetFolderId: 'livros' },
  { id: 'rule-md', enabled: true, field: 'format', value: 'MD', targetFolderId: 'notas' },
  { id: 'rule-txt', enabled: true, field: 'format', value: 'TXT', targetFolderId: 'notas' },
  {
    id: 'rule-artigo',
    enabled: true,
    field: 'contains',
    value: 'resumo',
    targetFolderId: 'artigos',
  },
];

export interface MoveSuggestion {
  docId: string;
  docTitle: string;
  fromFolderId: string;
  toFolderId: string;
  toFolderName: string;
  reason: string;
}

export interface TermCluster {
  term: string;
  docIds: string[];
  docTitles: string[];
}

const STOPWORDS = new Set([
  'a', 'o', 'e', 'de', 'da', 'do', 'das', 'dos', 'em', 'no', 'na', 'nos', 'nas',
  'um', 'uma', 'para', 'por', 'com', 'sem', 'que', 'se', 'ou', 'como', 'mais',
  'sobre', 'entre', 'the', 'and', 'of', 'to', 'in', 'is', 'for', 'it', 'that',
  'when', 'with', 'are', 'you', 'this', 'from', 'was', 'were', 'not', 'but',
  'uma', 'noite', 'aqui', 'pela', 'pelo', 'tipo', 'v1', '2027',
]);

/** 1) Sugestões por regras simples (formato / palavra-chave no título ou trecho). Nunca toca no Cofre. */
export function suggestByRules(
  documents: LibraryDocument[],
  folders: FolderItem[],
  rules: AutoRule[],
): MoveSuggestion[] {
  const folderMap = new Map(folders.map((f) => [f.id, f.name]));
  const suggestions: MoveSuggestion[] = [];

  for (const doc of documents) {
    if (doc.zone !== 'public') continue;
    for (const rule of rules) {
      if (!rule.enabled) continue;
      if (!folderMap.has(rule.targetFolderId)) continue;
      if (doc.folder === rule.targetFolderId) continue;

      const matched =
        rule.field === 'format'
          ? doc.format === (rule.value.toUpperCase() as DocFormat)
          : `${doc.title} ${doc.excerpt}`
              .toLowerCase()
              .includes(rule.value.trim().toLowerCase());

      if (matched) {
        suggestions.push({
          docId: doc.id,
          docTitle: doc.title,
          fromFolderId: doc.folder,
          toFolderId: rule.targetFolderId,
          toFolderName: folderMap.get(rule.targetFolderId) ?? rule.targetFolderId,
          reason:
            rule.field === 'format'
              ? `Formato ${rule.value}`
              : `Contém "${rule.value}"`,
        });
        break;
      }
    }
  }
  return suggestions;
}

/** 2) Sugestões por metadados internos (autor em EPUB/PDF). Nunca toca no Cofre. */
export function suggestByMetadata(
  documents: LibraryDocument[],
  folders: FolderItem[],
): MoveSuggestion[] {
  const suggestions: MoveSuggestion[] = [];
  for (const doc of documents) {
    if (doc.zone !== 'public' || !doc.author) continue;
    const authorFolderName = doc.author.trim();
    const existing = folders.find(
      (f) => f.zone === 'public' && f.name.toLowerCase() === authorFolderName.toLowerCase(),
    );
    const targetId = existing?.id ?? `author-${authorFolderName.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`;
    if (doc.folder === targetId) continue;
    suggestions.push({
      docId: doc.id,
      docTitle: doc.title,
      fromFolderId: doc.folder,
      toFolderId: targetId,
      toFolderName: authorFolderName,
      reason: `Autor: ${authorFolderName}`,
    });
  }
  return suggestions;
}

/** 3) Agrupamento local por termos frequentes (simulação FTS5). Nunca toca no Cofre. */
export function suggestByFtsTerms(documents: LibraryDocument[]): TermCluster[] {
  const termToDocs = new Map<string, Map<string, string>>();

  for (const doc of documents) {
    if (doc.zone !== 'public') continue;
    const tokens = `${doc.title} ${doc.excerpt}`
      .toLowerCase()
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .split(/[^a-z0-9]+/)
      .filter((t) => t.length >= 4 && !STOPWORDS.has(t));

    const uniqueTokens = new Set(tokens);
    for (const token of uniqueTokens) {
      let bucket = termToDocs.get(token);
      if (!bucket) {
        bucket = new Map();
        termToDocs.set(token, bucket);
      }
      bucket.set(doc.id, doc.title);
    }
  }

  return Array.from(termToDocs.entries())
    .filter(([, map]) => map.size >= 2)
    .sort((a, b) => b[1].size - a[1].size || a[0].localeCompare(b[0]))
    .slice(0, 6)
    .map(([term, map]) => ({
      term,
      docIds: Array.from(map.keys()),
      docTitles: Array.from(map.values()),
    }));
}
