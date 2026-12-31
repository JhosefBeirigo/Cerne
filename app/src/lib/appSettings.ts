import { ALL_FORMATS, type DocFormat, type ThemeId } from './cerneApi';
import { getBrowserLocalStorageSync } from './kvStore';
import { normalizeReaderFontId } from './readerFonts';
import type { StackPresetId } from './sidebarStacks';

export type SyncProviderId = 'local' | 'webdav' | 'syncthing' | 's3' | 'gdrive';

export type CoverSize = 'compact' | 'normal' | 'large';

export interface AppSettings {
  defaultView: 'grid' | 'list';
  coverSize?: CoverSize;
  showContinueShelf: boolean;
  syncReadingProgress: boolean;
  syncIntervalMinutes: number;
  autoSyncOnOpen?: boolean;
  syncProvider?: SyncProviderId;
  maxIndexMb: number;
  indexedFormats: DocFormat[];
  ocrEnabled: boolean;
  uiFontFamily: string;
  uiFontSize: number;
  stacksPreset: StackPresetId;
  onboardingDone: boolean;
}

export const DEFAULT_SETTINGS: AppSettings = {
  defaultView: 'grid',
  coverSize: 'normal',
  showContinueShelf: true,
  syncReadingProgress: true,
  syncIntervalMinutes: 15,
  autoSyncOnOpen: true,
  syncProvider: 'local',
  maxIndexMb: 2,
  indexedFormats: ['PDF', 'EPUB', 'DOCX', 'MD', 'TXT'],
  ocrEnabled: false,
  uiFontFamily: 'noto-sans',
  uiFontSize: 16,
  stacksPreset: 'detailed',
  onboardingDone: false,
};

export function parseTheme(saved: string | null): ThemeId {
  if (
    saved &&
    [
      'cerne-dark',
      'cerne-light',
      'lis',
      'dracula',
      'catppuccin-mocha',
      'nord',
      'gruvbox-dark',
      'solarized-light',
    ].includes(saved)
  ) {
    return saved as ThemeId;
  }
  return 'cerne-dark';
}

export function loadSavedTheme(): ThemeId {
  return parseTheme(getBrowserLocalStorageSync('cerne-theme'));
}

export function parseSettings(raw: string | null): AppSettings {
  try {
    if (raw) {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      if (parsed && typeof parsed === 'object') {
        const indexedFormats = Array.isArray(parsed.indexedFormats)
          ? parsed.indexedFormats.filter(
              (f): f is DocFormat =>
                typeof f === 'string' && ALL_FORMATS.includes(f as DocFormat),
            )
          : DEFAULT_SETTINGS.indexedFormats;
        return {
          defaultView: parsed.defaultView === 'list' ? 'list' : 'grid',
          coverSize:
            parsed.coverSize === 'compact' || parsed.coverSize === 'large'
              ? parsed.coverSize
              : 'normal',
          showContinueShelf:
            typeof parsed.showContinueShelf === 'boolean'
              ? parsed.showContinueShelf
              : DEFAULT_SETTINGS.showContinueShelf,
          syncReadingProgress:
            typeof parsed.syncReadingProgress === 'boolean'
              ? parsed.syncReadingProgress
              : DEFAULT_SETTINGS.syncReadingProgress,
          syncIntervalMinutes:
            typeof parsed.syncIntervalMinutes === 'number' &&
            Number.isFinite(parsed.syncIntervalMinutes)
              ? parsed.syncIntervalMinutes
              : DEFAULT_SETTINGS.syncIntervalMinutes,
          maxIndexMb:
            typeof parsed.maxIndexMb === 'number' && Number.isFinite(parsed.maxIndexMb)
              ? parsed.maxIndexMb
              : DEFAULT_SETTINGS.maxIndexMb,
          indexedFormats,
          ocrEnabled:
            typeof parsed.ocrEnabled === 'boolean'
              ? parsed.ocrEnabled
              : DEFAULT_SETTINGS.ocrEnabled,
          uiFontFamily: normalizeReaderFontId(parsed.uiFontFamily ?? DEFAULT_SETTINGS.uiFontFamily),
          uiFontSize:
            typeof parsed.uiFontSize === 'number' && Number.isFinite(parsed.uiFontSize)
              ? Math.min(24, Math.max(12, parsed.uiFontSize))
              : DEFAULT_SETTINGS.uiFontSize,
          stacksPreset:
            parsed.stacksPreset === 'minimal' ||
            parsed.stacksPreset === 'reading' ||
            parsed.stacksPreset === 'detailed'
              ? parsed.stacksPreset
              : DEFAULT_SETTINGS.stacksPreset,
          syncProvider:
            parsed.syncProvider === 'webdav' ||
            parsed.syncProvider === 'syncthing' ||
            parsed.syncProvider === 's3' ||
            parsed.syncProvider === 'gdrive' ||
            parsed.syncProvider === 'local'
              ? parsed.syncProvider
              : DEFAULT_SETTINGS.syncProvider,
          onboardingDone:
            typeof parsed.onboardingDone === 'boolean'
              ? parsed.onboardingDone
              : DEFAULT_SETTINGS.onboardingDone,
        };
      }
    }
  } catch {
    // ignore
  }
  return DEFAULT_SETTINGS;
}

export function loadSavedSettings(): AppSettings {
  return parseSettings(getBrowserLocalStorageSync('cerne-settings'));
}
