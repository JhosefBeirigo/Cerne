/** Definição das Pilhas (estilo Obsidian) da barra lateral e presets escolhidos no Onboarding / Configurações. */

import type { DocFormat, FolderItem, LibraryDocument } from './cerneApi';

export type StackPresetId = 'detailed' | 'minimal' | 'reading';

export interface StackChildDef {
  id: string;
  label: string;
  /** Caminho/trecho de pasta preferencial (ex: "PDF/Boletos"). */
  folderHint?: string;
  /** Palavras-chave para classificar arquivos ainda não movidos para subpastas. */
  keywords?: string[];
  /** Se true, captura os documentos do grupo que não caíram em nenhuma outra subpilha. */
  fallback?: boolean;
}

export interface StackGroupDef {
  id: string;
  label: string;
  formats: DocFormat[];
  children: StackChildDef[];
}

export const STACK_PRESET_OPTIONS: {
  id: StackPresetId;
  label: string;
  description: string;
}[] = [
  {
    id: 'detailed',
    label: 'Completa (recomendada)',
    description: 'PDF com Boletos, Notas Fiscais, Contratos, Artigos e Relatórios; Planilhas e Notas.',
  },
  {
    id: 'minimal',
    label: 'Minimalista',
    description: 'Apenas os 4 grupos principais (PDF, Planilhas, Notas e Livros), sem subpastas.',
  },
  {
    id: 'reading',
    label: 'Foco em leitura',
    description: 'Livros em destaque no topo, seguido de PDFs de estudo/artigos e Notas de resumo.',
  },
];

const PDF_CHILDREN: StackChildDef[] = [
  {
    id: 'boletos',
    label: 'Boletos',
    folderHint: 'boletos',
    keywords: ['boleto', 'fatura', 'vencimento', 'codigo de barras', 'código de barras', 'pagavel'],
  },
  {
    id: 'notas-fiscais',
    label: 'Notas Fiscais',
    folderHint: 'notas fiscais',
    keywords: ['nota fiscal', 'nf-e', 'nfe', 'nfs-e', 'nfse', 'danfe', 'cupom fiscal', 'cnpj'],
  },
  {
    id: 'contratos',
    label: 'Contratos & Docs',
    folderHint: 'contratos',
    keywords: ['contrato', 'clausula', 'cláusula', 'termo', 'certificado', 'comprovante', 'mei', 'cpf'],
  },
  {
    id: 'artigos',
    label: 'Artigos',
    folderHint: 'artigos',
    keywords: ['artigo', 'paper', 'abstract', 'academico', 'acadêmico', 'tcc', 'monografia'],
  },
  {
    id: 'relatorios',
    label: 'Relatórios',
    folderHint: 'relatórios',
    keywords: ['relatorio', 'relatório', 'report', 'balanco', 'balanço', 'fechamento'],
  },
  {
    id: 'documentos',
    label: 'Documentos',
    folderHint: 'documentos',
    fallback: true,
  },
];

const PLANILHAS_CHILDREN: StackChildDef[] = [
  {
    id: 'precificacao',
    label: 'Precificação',
    folderHint: 'precificação',
    keywords: ['preco', 'preço', 'precifica', 'margem', 'custo', 'orcamento', 'orçamento', 'tabela'],
  },
  {
    id: 'relatorios',
    label: 'Relatórios',
    folderHint: 'relatórios',
    keywords: ['relatorio', 'relatório', 'vendas', 'financeiro', 'fluxo', 'dre', 'dashboard'],
  },
  {
    id: 'geral',
    label: 'Geral',
    folderHint: 'geral',
    fallback: true,
  },
];

const NOTAS_CHILDREN: StackChildDef[] = [
  {
    id: 'resumos',
    label: 'Resumos',
    folderHint: 'resumos',
    keywords: ['resumo', 'summary', 'fichamento', 'anotacao', 'anotação', 'revisao', 'revisão'],
  },
];

export function getStackGroups(preset: StackPresetId): StackGroupDef[] {
  if (preset === 'minimal') {
    return [
      { id: 'pdf', label: 'PDF', formats: ['PDF'], children: [] },
      { id: 'planilhas', label: 'Planilhas', formats: ['XLSX', 'ODS', 'XLS'], children: [] },
      { id: 'notas', label: 'Notas', formats: ['MD', 'TXT'], children: [] },
      { id: 'livros', label: 'Livros', formats: ['EPUB'], children: [] },
    ];
  }
  if (preset === 'reading') {
    return [
      { id: 'livros', label: 'Livros', formats: ['EPUB'], children: [] },
      {
        id: 'pdf',
        label: 'PDF',
        formats: ['PDF'],
        children: [
          PDF_CHILDREN[3], // Artigos
          PDF_CHILDREN[5], // Documentos
        ],
      },
      { id: 'notas', label: 'Notas', formats: ['MD', 'TXT'], children: NOTAS_CHILDREN },
      { id: 'planilhas', label: 'Planilhas', formats: ['XLSX', 'ODS', 'XLS'], children: [] },
    ];
  }
  // 'detailed' — exatamente a estrutura pedida pelo usuário
  return [
    { id: 'pdf', label: 'PDF', formats: ['PDF'], children: PDF_CHILDREN },
    {
      id: 'planilhas',
      label: 'Planilhas',
      formats: ['XLSX', 'ODS', 'XLS'],
      children: PLANILHAS_CHILDREN,
    },
    { id: 'notas', label: 'Notas', formats: ['MD', 'TXT'], children: NOTAS_CHILDREN },
    { id: 'livros', label: 'Livros', formats: ['EPUB'], children: [] },
  ];
}

function fold(value: string): string {
  return value
    .toLowerCase()
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '');
}

function matchesSpecificChild(
  doc: LibraryDocument,
  folderNameById: Map<string, string>,
  child: StackChildDef,
): boolean {
  const folderName = fold(folderNameById.get(doc.folder) ?? '');
  const pathText = fold(doc.logicalPath);
  const titleText = fold(doc.title);
  const excerptText = fold(doc.excerpt);

  if (child.folderHint) {
    const hint = fold(child.folderHint);
    if (folderName.includes(hint) || pathText.includes(`/${hint}`) || pathText.startsWith(`${hint}/`)) {
      return true;
    }
  }
  if (child.keywords && child.keywords.length > 0) {
    const haystack = `${titleText} ${excerptText}`;
    if (child.keywords.some((kw) => haystack.includes(fold(kw)))) {
      return true;
    }
  }
  return false;
}

export function classifyDocIntoChild(
  doc: LibraryDocument,
  group: StackGroupDef,
  folderNameById: Map<string, string>,
): string | null {
  if (!group.formats.includes(doc.format)) return null;
  if (group.children.length === 0) return null;

  for (const child of group.children) {
    if (child.fallback) continue;
    if (matchesSpecificChild(doc, folderNameById, child)) {
      return child.id;
    }
  }
  const fallback = group.children.find((c) => c.fallback);
  return fallback?.id ?? null;
}

export function matchesStackFilter(
  doc: LibraryDocument,
  preset: StackPresetId,
  folders: FolderItem[],
  groupId: string,
  childId?: string,
): boolean {
  if (doc.zone !== 'public' || doc.deletedAt) return false;
  const groups = getStackGroups(preset);
  const group = groups.find((g) => g.id === groupId);
  if (!group) return false;
  if (!group.formats.includes(doc.format)) return false;
  if (!childId) return true;
  const folderNameById = new Map(folders.map((f) => [f.id, f.name]));
  return classifyDocIntoChild(doc, group, folderNameById) === childId;
}
