import type { CustomRuleAction, CustomRuleMatchType } from '../stores/desktop';

export type QuickRuleMatchChoice =
  | 'auto'
  | 'DOMAIN-SUFFIX'
  | 'DOMAIN'
  | 'DOMAIN-KEYWORD'
  | 'IP-CIDR';

export interface ParsedRulePreview {
  matchType: CustomRuleMatchType;
  value: string;
}

export function isValidIPv4(ip: string): boolean {
  const parts = ip.split('.');
  if (parts.length !== 4) return false;
  return parts.every((part) => {
    if (!/^\d{1,3}$/.test(part)) return false;
    if (part.length > 1 && part.startsWith('0')) return false;
    const n = Number(part);
    return n >= 0 && n <= 255;
  });
}

export function isValidIPv6(ip: string): boolean {
  if (!ip || !ip.includes(':')) return false;
  if (/[^0-9a-fA-F:.]/.test(ip)) return false;
  const halves = ip.split('::');
  if (halves.length > 2) return false;

  const parseGroups = (segment: string, allowIPv4Tail: boolean): number | null => {
    if (!segment) return 0;
    const parts = segment.split(':');
    let count = 0;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      if (allowIPv4Tail && i === parts.length - 1 && part.includes('.')) {
        if (!isValidIPv4(part)) return null;
        count += 2;
      } else {
        if (!/^[0-9a-fA-F]{1,4}$/.test(part)) return null;
        count += 1;
      }
    }
    return count;
  };

  if (halves.length === 1) {
    return parseGroups(halves[0], true) === 8;
  }
  const left = parseGroups(halves[0], false);
  const right = parseGroups(halves[1], true);
  if (left === null || right === null) return false;
  return left + right < 8;
}

function looksLikeCIDR(value: string): boolean {
  const parts = value.split('/');
  if (parts.length !== 2) return false;
  if (!/^\d+$/.test(parts[1])) return false;
  return isValidIPv4(parts[0]) || isValidIPv6(parts[0]);
}

function stripURLWrapper(input: string): string {
  let value = input;
  const schemeIdx = value.indexOf('://');
  if (schemeIdx !== -1) {
    value = value.slice(schemeIdx + 3);
  }
  if (!looksLikeCIDR(value)) {
    const cut = [value.indexOf('/'), value.indexOf('?'), value.indexOf('#')].filter((i) => i !== -1);
    if (cut.length > 0) {
      value = value.slice(0, Math.min(...cut));
    }
  }
  if (value.startsWith('[')) {
    const close = value.indexOf(']');
    if (close !== -1) {
      return value.slice(1, close).trim();
    }
  }
  const firstColon = value.indexOf(':');
  if (firstColon !== -1 && value.indexOf(':', firstColon + 1) === -1) {
    const port = value.slice(firstColon + 1);
    if (/^\d+$/.test(port)) {
      value = value.slice(0, firstColon);
    }
  }
  return value.trim();
}

function normalizeIPv4OrCIDR(input: string): string | null {
  const parts = input.split('/');
  if (parts.length === 1) {
    return isValidIPv4(input) ? `${input}/32` : null;
  }
  if (parts.length === 2 && /^\d{1,2}$/.test(parts[1])) {
    const prefix = Number(parts[1]);
    if (isValidIPv4(parts[0]) && prefix >= 0 && prefix <= 32) {
      return `${parts[0]}/${prefix}`;
    }
  }
  return null;
}

function normalizeIPv6OrCIDR(input: string): string | null {
  const parts = input.split('/');
  if (parts.length === 1) {
    return isValidIPv6(input) ? `${input.toLowerCase()}/128` : null;
  }
  if (parts.length === 2 && /^\d{1,3}$/.test(parts[1])) {
    const prefix = Number(parts[1]);
    if (isValidIPv6(parts[0]) && prefix >= 0 && prefix <= 128) {
      return `${parts[0].toLowerCase()}/${prefix}`;
    }
  }
  return null;
}

function isValidDomain(domain: string): boolean {
  if (!domain || domain.length > 253) return false;
  const labels = domain.split('.');
  if (labels.length < 2) return false;
  const tld = labels[labels.length - 1];
  if (/^\d+$/.test(tld)) return false;
  return labels.every(
    (label) =>
      label.length >= 1
      && label.length <= 63
      && !label.startsWith('-')
      && !label.endsWith('-')
      && /^[a-z0-9_-]+$/.test(label)
  );
}

export function resolvePreferredMatchType(
  rawInput: string,
  choice: QuickRuleMatchChoice
): CustomRuleMatchType | null {
  if (choice === 'auto') return null;
  if (choice === 'IP-CIDR') {
    const cleaned = stripURLWrapper(rawInput.trim());
    const host = cleaned.split('/')[0] ?? '';
    return isValidIPv6(host) ? 'IP-CIDR6' : 'IP-CIDR';
  }
  return choice;
}

export function parseRulePreview(
  rawInput: string,
  choice: QuickRuleMatchChoice
): ParsedRulePreview | null {
  const trimmed = rawInput.trim();
  if (!trimmed || /[,\n\r"']/.test(trimmed)) return null;

  const preferred = resolvePreferredMatchType(trimmed, choice);
  if (preferred === 'DOMAIN-KEYWORD') {
    const keyword = trimmed.toLowerCase();
    if (/\s/.test(keyword)) return null;
    return { matchType: 'DOMAIN-KEYWORD', value: keyword };
  }

  const cleaned = stripURLWrapper(trimmed);
  if (!cleaned) return null;

  const v4 = normalizeIPv4OrCIDR(cleaned);
  if (v4) {
    if (preferred && preferred !== 'IP-CIDR') return null;
    return { matchType: 'IP-CIDR', value: v4 };
  }

  const v6 = normalizeIPv6OrCIDR(cleaned);
  if (v6) {
    if (preferred && preferred !== 'IP-CIDR6') return null;
    return { matchType: 'IP-CIDR6', value: v6 };
  }

  if (preferred === 'IP-CIDR' || preferred === 'IP-CIDR6') return null;

  let domain = cleaned.toLowerCase();
  while (domain.startsWith('*.')) domain = domain.slice(2);
  while (domain.startsWith('.')) domain = domain.slice(1);
  while (domain.endsWith('.')) domain = domain.slice(0, -1);

  if (!isValidDomain(domain)) return null;
  return { matchType: preferred ?? 'DOMAIN-SUFFIX', value: domain };
}

export function formatRulePreview(parsed: ParsedRulePreview, action: CustomRuleAction): string {
  const isIP = parsed.matchType === 'IP-CIDR' || parsed.matchType === 'IP-CIDR6';
  return isIP
    ? `${parsed.matchType},${parsed.value},${action},no-resolve`
    : `${parsed.matchType},${parsed.value},${action}`;
}
