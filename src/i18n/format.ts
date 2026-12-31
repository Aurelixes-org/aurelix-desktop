import { catalog, type Locale } from './catalog';
import { useLocale } from '../stores/preferences';

export function useCopy() {
  const locale = useLocale();
  return { locale, t: catalog[locale] };
}

export function fmt(template: string, ...values: (string | number)[]) {
  let i = 0;
  return template.replace(/%[@d]/g, () => String(values[i++] ?? ''));
}

export function displayVersion(version: string | null | undefined, fallback = '') {
  const raw = (version ?? '').trim() || fallback;
  if (!raw) return '';
  return raw
    .replace(/^v/i, '')
    .replace(/\s*\([^)]*\)\s*$/, '')
    .replace(/\+.*$/, '')
    .trim();
}

export function bytes(value: string | number | bigint | null | undefined, locale: Locale) {
  const n = Math.max(0, Number(value ?? 0));
  const units = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte'] as const;
  const order = Math.max(0, Math.min(4, Math.floor(Math.log(Math.max(1, n)) / Math.log(1000))));
  return new Intl.NumberFormat(locale, {
    style: 'unit',
    unit: units[order],
    unitDisplay: 'narrow',
    maximumFractionDigits: order ? 1 : 0,
  }).format(n / 1000 ** order);
}

export function date(value: string, locale: Locale, withTime = false) {
  const n = Date.parse(value);
  if (!Number.isFinite(n)) {
    return catalog[locale].dateUnknown;
  }
  return new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
    ...(withTime ? { timeStyle: 'short' } : {}),
  }).format(n);
}
