/**
 * Pure parsers for Antigravity Refresh Token (RT) login and multi-format input detection.
 *
 * Supports:
 * 1. Single Google OAuth Refresh Token (`1//...`)
 * 2. Multi-line / batch Refresh Tokens
 * 3. JSON object or array containing `refresh_token`, `refreshToken`, `token.refresh_token`, or `token.refreshToken`
 * 4. Arbitrary pasted text / logs / delimited lines containing embedded `1//...` tokens
 */

const GOOGLE_RT_REGEX = /1\/\/[a-zA-Z0-9._\-]+/g;

function extractTokensFromJsonValue(value: unknown, out: string[]): void {
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (trimmed.startsWith('1//')) {
      out.push(trimmed);
    }
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) {
      extractTokensFromJsonValue(item, out);
    }
    return;
  }
  if (value && typeof value === 'object') {
    const rec = value as Record<string, unknown>;
    const direct =
      (typeof rec.refresh_token === 'string' && rec.refresh_token) ||
      (typeof rec.refreshToken === 'string' && rec.refreshToken);
    if (direct && direct.trim().startsWith('1//')) {
      out.push(direct.trim());
    }
    if (rec.token && typeof rec.token === 'object') {
      extractTokensFromJsonValue(rec.token, out);
    }
    if (Array.isArray(rec.accounts)) {
      extractTokensFromJsonValue(rec.accounts, out);
    }
  }
}

export function extractAntigravityRefreshTokens(input: string): string[] {
  const trimmed = input.trim();
  if (!trimmed) return [];

  const tokens: string[] = [];

  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      const parsed = JSON.parse(trimmed);
      extractTokensFromJsonValue(parsed, tokens);
    } catch {
      // Fallback to regex extraction below
    }
  }

  if (tokens.length === 0) {
    // Export rows may place fields after the RT. Hyphens are legal inside
    // Google tokens, so the regex alone would swallow the column separator.
    const matches = trimmed.split(/\r?\n/).flatMap((line) =>
      line.split('----').flatMap((field) => field.match(GOOGLE_RT_REGEX) ?? []),
    );
    if (matches) {
      for (const m of matches) {
        const clean = m.replace(/[.,;:!?)\]}"']+$/g, '');
        if (clean.length >= 12) {
          tokens.push(clean);
        }
      }
    }
  }

  return Array.from(new Set(tokens));
}

export interface RtInputSummary {
  tokens: string[];
  hasJsonStructure: boolean;
  hasDelimitedLines: boolean;
}

export function summarizeAntigravityRtInput(input: string): RtInputSummary {
  const trimmed = input.trim();
  const tokens = extractAntigravityRefreshTokens(trimmed);
  const hasJsonStructure =
    (trimmed.startsWith('{') && trimmed.endsWith('}')) ||
    (trimmed.startsWith('[') && trimmed.endsWith(']'));
  const hasDelimitedLines =
    !hasJsonStructure &&
    trimmed
      .split(/\r?\n/)
      .some((line) => line.trim().includes('----'));

  return {
    tokens,
    hasJsonStructure,
    hasDelimitedLines,
  };
}
