import { describe, expect, it } from 'vitest';
import { DEFAULT_SETTINGS, parseSettings, parseTheme } from '../appSettings';
import {
  getCachedCover,
  invalidateCachedCover,
  setCachedCover,
} from '../coverCache';
import { cleanBookTitle, formatBookDisplayName } from '../filenameSanitizer';
import { extractSmartDocSummary } from '../metadataEnricher';
import { getStackGroups } from '../sidebarStacks';

describe('appSettings', () => {
  it('faz parse seguro de temas e configurações com limites válidos', () => {
    expect(parseTheme('dracula')).toBe('dracula');
    expect(parseTheme('desconhecido')).toBe('cerne-dark');

    const parsed = parseSettings(
      JSON.stringify({
        defaultView: 'list',
        coverSize: 'large',
        uiFontSize: 99,
        syncProvider: 'syncthing',
        onboardingDone: true,
      }),
    );
    expect(parsed.defaultView).toBe('list');
    expect(parsed.coverSize).toBe('large');
    expect(parsed.uiFontSize).toBe(24);
    expect(parsed.syncProvider).toBe('syncthing');
    expect(parsed.onboardingDone).toBe(true);
    expect(parseSettings('{json invalido')).toEqual(DEFAULT_SETTINGS);
  });
});

describe('filenameSanitizer', () => {
  it('limpa ruído de download e formata Obra — Escritor', () => {
    expect(cleanBookTitle('Dom_Casmurro_(z-lib.org)_[2020]')).toContain('Dom Casmurro');
    expect(formatBookDisplayName('Dom Casmurro', 'Machado de Assis')).toBe(
      'Dom Casmurro — Machado de Assis',
    );
  });
});

describe('metadataEnricher', () => {
  it('identifica boletos e extrai valor e vencimento', () => {
    const summary = extractSmartDocSummary(
      'Boleto Condominio',
      'Vencimento 15/08/2026 Valor R$ 450,00',
      'PDF',
    );
    expect(summary.docType).toBe('Boleto');
    expect(summary.amount).toContain('450');
    expect(summary.dueDate).toContain('15/08/2026');
  });
});

describe('coverCache (modo navegador)', () => {
  it('armazena, recupera e invalida entradas LRU corretamente', () => {
    setCachedCover('doc-test-1', 'data:image/webp;base64,UklGRtest');
    expect(getCachedCover('doc-test-1')).toBe('data:image/webp;base64,UklGRtest');
    invalidateCachedCover('doc-test-1');
    expect(getCachedCover('doc-test-1')).toBeUndefined();
  });
});

describe('sidebarStacks', () => {
  it('retorna grupos para todos os presets suportados', () => {
    expect(getStackGroups('detailed').length).toBeGreaterThan(0);
    expect(getStackGroups('minimal').length).toBeGreaterThan(0);
    expect(getStackGroups('reading').length).toBeGreaterThan(0);
  });
});
