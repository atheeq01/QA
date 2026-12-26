export const COLOR_THEMES = [
  { id: 'neutral', label: 'Default' },
  { id: 'soft', label: 'Soft gray' },
  { id: 'stone', label: 'Stone' },
] as const;

export type ColorTheme = (typeof COLOR_THEMES)[number]['id'];
export type ColorScheme = 'system' | 'light' | 'dark';
export type RadiusPreset = 'none' | 'small' | 'default' | 'large';

export function readColorTheme(): ColorTheme {
  try {
    const v = localStorage.getItem('qaforge-theme');
    if (COLOR_THEMES.some((t) => t.id === v)) return v as ColorTheme;
  } catch {
    // ignore
  }
  return 'neutral';
}

export function applyColorTheme(theme: ColorTheme) {
  const el = document.documentElement;
  el.dataset.tone = theme;
  try {
    localStorage.setItem('qaforge-theme', theme);
  } catch {
    // ignore
  }
}

export function readColorScheme(): ColorScheme {
  try {
    const v = localStorage.getItem('qaforge-scheme');
    if (v === 'light' || v === 'dark' || v === 'system') return v;
  } catch {
    // ignore
  }
  return 'dark';
}

export function applyColorScheme(scheme: ColorScheme) {
  try {
    localStorage.setItem('qaforge-scheme', scheme);
  } catch {
    // ignore
  }
  const prefersDark =
    typeof window !== 'undefined' &&
    window.matchMedia &&
    window.matchMedia('(prefers-color-scheme: dark)').matches;
  const isDark = scheme === 'dark' || (scheme === 'system' && prefersDark);
  document.documentElement.dataset.theme = isDark ? 'dark' : 'light';
  document.documentElement.classList.toggle('dark', isDark);
}

export function readRadiusPreset(): RadiusPreset {
  try {
    const v = localStorage.getItem('qaforge-radius');
    if (v === 'none' || v === 'small' || v === 'default' || v === 'large') return v;
  } catch {
    // ignore
  }
  return 'default';
}

export function applyRadiusPreset(radius: RadiusPreset) {
  document.documentElement.setAttribute('data-radius', radius);
  try {
    localStorage.setItem('qaforge-radius', radius);
  } catch {
    // ignore
  }
}
