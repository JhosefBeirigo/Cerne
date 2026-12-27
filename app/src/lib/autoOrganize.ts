import type { DocFormat, FolderItem, LibraryDocument } from './cerneApi';

export type AutoRuleMatchField = 'format' | 'title' | 'content';

export interface AutoRule {
  id: string;
  enabled: boolean;
  field: AutoRuleMatchField;
  /** Para `title`/`content`, aceita múltiplas palavras-chave separadas por vírgula (qualquer uma aciona a regra). */
  value: string;
  targetFolderId: string;
  /** Nome opcional caso a pasta ainda não exista (ex.: "Notas Fiscais"). */
  targetFolderName?: string;
}

export const DEFAULT_AUTO_RULES: AutoRule[] = [
  // ── Árvore PDF (regras específicas antes do fallback PDF/Documentos) ──
  {
    id: 'rule-boleto',
    enabled: true,
    field: 'content',
    value: 'boleto, linha digitavel, codigo de barras, vencimento, beneficiario, nosso numero',
    targetFolderId: 'pdf-boletos',
    targetFolderName: 'PDF/Boletos',
  },
  {
    id: 'rule-nfe',
    enabled: true,
    field: 'content',
    value: 'nota fiscal, danfe, nf-e, nfe, cnpj, recibo, chave de acesso',
    targetFolderId: 'pdf-notas-fiscais',
    targetFolderName: 'PDF/Notas Fiscais',
  },
  {
    id: 'rule-contrato',
    enabled: true,
    field: 'content',
    value: 'contrato, clausula, cpf, rg, certidao, comprovante, extrato, procuracao',
    targetFolderId: 'pdf-contratos',
    targetFolderName: 'PDF/Contratos & Docs',
  },
  {
    id: 'rule-artigo-acad',
    enabled: true,
    field: 'content',
    value: 'abstract, doi, isbn, referencias, bibliografia, dissertacao, tese, artigo',
    targetFolderId: 'pdf-artigos',
    targetFolderName: 'PDF/Artigos',
  },
  {
    id: 'rule-relatorio-pdf',
    enabled: true,
    field: 'content',
    value: 'relatorio, analise, indicadores, resultados, balanco',
    targetFolderId: 'pdf-relatorios',
    targetFolderName: 'PDF/Relatórios',
  },
  {
    id: 'rule-resumo',
    enabled: true,
    field: 'content',
    value: 'resumo, sintese, fichamento, anotacoes',
    targetFolderId: 'notas-resumos',
    targetFolderName: 'Notas/Resumos',
  },
  // ── Árvore Planilhas ──
  {
    id: 'rule-planilha-preco',
    enabled: true,
    field: 'content',
    value: 'precificacao, preco, custo, margem, markup, orcamento',
    targetFolderId: 'planilhas-precificacao',
    targetFolderName: 'Planilhas/Precificação',
  },
  {
    id: 'rule-planilha-rel',
    enabled: true,
    field: 'content',
    value: 'dre, fluxo de caixa, financeiro, vendas, planilha relatorio',
    targetFolderId: 'planilhas-relatorios',
    targetFolderName: 'Planilhas/Relatórios',
  },
  {
    id: 'rule-xlsx',
    enabled: true,
    field: 'format',
    value: 'XLSX',
    targetFolderId: 'planilhas-geral',
    targetFolderName: 'Planilhas/Geral',
  },
  {
    id: 'rule-ods',
    enabled: true,
    field: 'format',
    value: 'ODS',
    targetFolderId: 'planilhas-geral',
    targetFolderName: 'Planilhas/Geral',
  },
  {
    id: 'rule-xls',
    enabled: true,
    field: 'format',
    value: 'XLS',
    targetFolderId: 'planilhas-geral',
    targetFolderName: 'Planilhas/Geral',
  },
  // ── Árvore Livros / Notas / PDF Fallback ──
  { id: 'rule-epub', enabled: true, field: 'format', value: 'EPUB', targetFolderId: 'livros' },
  { id: 'rule-md', enabled: true, field: 'format', value: 'MD', targetFolderId: 'notas' },
  { id: 'rule-txt', enabled: true, field: 'format', value: 'TXT', targetFolderId: 'notas' },
  {
    id: 'rule-pdf',
    enabled: true,
    field: 'format',
    value: 'PDF',
    targetFolderId: 'pdf-documentos',
    targetFolderName: 'PDF/Documentos',
  },
];

function normalizeText(input: string): string {
  return input
    .toLowerCase()
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '');
}

function splitKeywords(raw: string): string[] {
  return raw
    .split(',')
    .map((k) => normalizeText(k.trim()))
    .filter((k) => k.length > 0);
}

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

/** 1) Sugestões por regras simples (formato, título ou palavra-chave dentro da página). Nunca toca no Cofre. */
export function suggestByRules(
  documents: LibraryDocument[],
  folders: FolderItem[],
  rules: AutoRule[],
): MoveSuggestion[] {
  const folderMap = new Map(folders.map((f) => [f.id, f.name]));
  const suggestions: MoveSuggestion[] = [];

  for (const doc of documents) {
    if (doc.zone !== 'public' || doc.deletedAt) continue;
    const normTitle = normalizeText(doc.title);
    const normContent = normalizeText(doc.excerpt);

    for (const rule of rules) {
      if (!rule.enabled) continue;
      const targetName = folderMap.get(rule.targetFolderId) ?? rule.targetFolderName;
      if (!targetName) continue;
      if (doc.folder === rule.targetFolderId) continue;

      let matched = false;
      let reason = '';

      if (rule.field === 'format') {
        matched = doc.format === (rule.value.toUpperCase() as DocFormat);
        reason = `Formato ${rule.value}`;
      } else {
        const keywords = splitKeywords(rule.value);
        const haystack =
          rule.field === 'title' ? normTitle : `${normTitle} ${normContent}`;
        const hit = keywords.find((kw) => haystack.includes(kw));
        if (hit) {
          matched = true;
          reason =
            rule.field === 'title'
              ? `Título: "${hit}"`
              : `No texto: "${hit}"`;
        }
      }

      if (matched) {
        suggestions.push({
          docId: doc.id,
          docTitle: doc.title,
          fromFolderId: doc.folder,
          toFolderId: rule.targetFolderId,
          toFolderName: targetName,
          reason,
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
    if (doc.zone !== 'public' || doc.deletedAt || !doc.author) continue;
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
    if (doc.zone !== 'public' || doc.deletedAt) continue;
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
