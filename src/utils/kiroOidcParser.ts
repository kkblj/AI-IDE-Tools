import type {
  KiroOidcCredentialInput,
  KiroOidcLoginType,
  KiroSocialProvider,
} from '../services/kiroService';

export interface AwsRegionOption {
  value: string;
  label: string;
}

export const KIRO_AWS_REGIONS: readonly AwsRegionOption[] = [
  { value: 'us-east-1', label: 'us-east-1 (US East - N. Virginia)' },
  { value: 'us-east-2', label: 'us-east-2 (US East - Ohio)' },
  { value: 'us-west-1', label: 'us-west-1 (US West - N. California)' },
  { value: 'us-west-2', label: 'us-west-2 (US West - Oregon)' },
  { value: 'eu-west-1', label: 'eu-west-1 (Europe - Ireland)' },
  { value: 'eu-west-2', label: 'eu-west-2 (Europe - London)' },
  { value: 'eu-west-3', label: 'eu-west-3 (Europe - Paris)' },
  { value: 'eu-central-1', label: 'eu-central-1 (Europe - Frankfurt)' },
  { value: 'eu-north-1', label: 'eu-north-1 (Europe - Stockholm)' },
  { value: 'eu-south-1', label: 'eu-south-1 (Europe - Milan)' },
  { value: 'ap-northeast-1', label: 'ap-northeast-1 (Asia Pacific - Tokyo)' },
  { value: 'ap-northeast-2', label: 'ap-northeast-2 (Asia Pacific - Seoul)' },
  { value: 'ap-northeast-3', label: 'ap-northeast-3 (Asia Pacific - Osaka)' },
  { value: 'ap-southeast-1', label: 'ap-southeast-1 (Asia Pacific - Singapore)' },
  { value: 'ap-southeast-2', label: 'ap-southeast-2 (Asia Pacific - Sydney)' },
  { value: 'ap-south-1', label: 'ap-south-1 (Asia Pacific - Mumbai)' },
  { value: 'ap-east-1', label: 'ap-east-1 (Asia Pacific - Hong Kong)' },
  { value: 'ca-central-1', label: 'ca-central-1 (Canada - Central)' },
  { value: 'sa-east-1', label: 'sa-east-1 (South America - Sao Paulo)' },
  { value: 'me-south-1', label: 'me-south-1 (Middle East - Bahrain)' },
  { value: 'af-south-1', label: 'af-south-1 (Africa - Cape Town)' },
] as const;

export const KIRO_KNOWN_REGION_SET = new Set<string>(
  KIRO_AWS_REGIONS.map((item) => item.value),
);

export interface KiroOidcBatchDefaults {
  loginType: KiroOidcLoginType;
  socialProvider: KiroSocialProvider;
  region: string;
}

export interface ParsedKiroOidcBatchEntry {
  input: KiroOidcCredentialInput;
  rawSource: string;
}

/**
 * Splits a delimited credential line using kiro-account-manager's exact convention:
 * - `----` (preserving extra hyphens inside adjacent tokens)
 * - `|`
 * - `\t`
 * - 2+ consecutive spaces
 */
export function splitKiroCredentialLine(line: string): string[] {
  if (line.includes('----')) {
    const parts: string[] = [];
    const re = /-{4,}/g;
    let last = 0;
    let match: RegExpExecArray | null;
    while ((match = re.exec(line)) !== null) {
      parts.push(line.slice(last, match.index) + '-'.repeat(match[0].length - 4));
      last = match.index + match[0].length;
    }
    parts.push(line.slice(last));
    return parts.map((item) => item.trim());
  }
  if (line.includes('|')) {
    return line.split('|').map((item) => item.trim());
  }
  if (line.includes('\t')) {
    return line.split('\t').map((item) => item.trim());
  }
  return line.split(/\s{2,}/).map((item) => item.trim());
}

function asNonEmptyString(value: unknown): string | undefined {
  if (typeof value !== 'string') return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function pickField(
  sources: Array<Record<string, unknown>>,
  keys: string[],
): string | undefined {
  for (const source of sources) {
    for (const key of keys) {
      const value = asNonEmptyString(source[key]);
      if (value) return value;
    }
  }
  return undefined;
}

function inferLoginTypeAndProvider(
  rawAuthMethod: string | undefined,
  rawProvider: string | undefined,
  clientId: string | undefined,
  clientSecret: string | undefined,
  defaults: KiroOidcBatchDefaults,
): { loginType: KiroOidcLoginType; socialProvider?: KiroSocialProvider } {
  const authMethod = rawAuthMethod?.toLowerCase();
  const provider = rawProvider?.toLowerCase();

  // Explicit login types must survive import, regardless of the dialog defaults.
  if (['enterprise', 'iam_sso', 'internal', 'external_idp'].includes(authMethod ?? '')) {
    return { loginType: 'enterprise' };
  }
  if (['builderid', 'builder_id', 'awsidc'].includes(authMethod ?? '')) {
    return { loginType: 'builderId' };
  }

  if (authMethod === 'social' || provider === 'google' || provider === 'github') {
    const socialProvider: KiroSocialProvider =
      provider === 'github'
        ? 'Github'
        : provider === 'google'
          ? 'Google'
          : defaults.socialProvider;
    return { loginType: 'social', socialProvider };
  }

  if (provider === 'enterprise' || provider === 'iam_sso' || provider === 'internal') {
    return { loginType: 'enterprise' };
  }

  if (
    provider === 'builderid' ||
    provider === 'builder_id' ||
    provider === 'awsidc' ||
    authMethod === 'idc'
  ) {
    return { loginType: 'builderId' };
  }

  if (!clientId && !clientSecret) {
    return { loginType: 'social', socialProvider: defaults.socialProvider };
  }

  if (defaults.loginType === 'social') {
    return { loginType: 'builderId' };
  }

  return { loginType: defaults.loginType };
}

function parseJsonOidcItem(
  item: unknown,
  defaults: KiroOidcBatchDefaults,
): ParsedKiroOidcBatchEntry | null {
  if (!item || typeof item !== 'object' || Array.isArray(item)) {
    return null;
  }
  const root = item as Record<string, unknown>;
  const sources: Array<Record<string, unknown>> = [];
  for (const nestedKey of ['credentials', 'kiro_auth_token_raw', 'authToken', 'token', 'auth']) {
    const nested = root[nestedKey];
    if (nested && typeof nested === 'object' && !Array.isArray(nested)) {
      sources.push(nested as Record<string, unknown>);
    }
  }
  sources.push(root);

  const refreshToken = pickField(sources, ['refreshToken', 'refresh_token', 'refreshTokenJwt']);
  if (!refreshToken) {
    return null;
  }

  const clientId = pickField(sources, ['clientId', 'client_id']);
  const clientSecret = pickField(sources, ['clientSecret', 'client_secret']);
  const region =
    pickField(sources, ['region', 'idcRegion', 'idc_region', 'authRegion', 'auth_region']) ||
    defaults.region ||
    'us-east-1';
  const rawAuthMethod = pickField(sources, ['authMethod', 'auth_method', 'loginType', 'login_type']);
  const rawProvider = pickField(sources, ['provider', 'idp', 'loginProvider', 'login_provider', 'socialProvider']);
  const startUrl = pickField(sources, ['startUrl', 'start_url', 'issuerUrl', 'issuer_url']);
  const clientIdHash = pickField(sources, ['clientIdHash', 'client_id_hash']);
  const label = pickField(sources, ['email', 'userEmail', 'nickname', 'label']);

  const { loginType, socialProvider } = inferLoginTypeAndProvider(
    rawAuthMethod,
    rawProvider,
    clientId,
    clientSecret,
    defaults,
  );

  return {
    input: {
      refreshToken,
      clientId: loginType === 'social' ? undefined : clientId,
      clientSecret: loginType === 'social' ? undefined : clientSecret,
      region,
      loginType,
      socialProvider,
      startUrl,
      clientIdHash,
      label,
    },
    rawSource: JSON.stringify(item),
  };
}

function isLikelyRegion(value: string | undefined): boolean {
  if (!value) return false;
  return /^[a-z]{2}(-[a-z0-9]+)+-\d+$/.test(value.trim());
}

/**
 * Parses OIDC batch credentials from:
 * 1. JSON array or single JSON object (supports kiro-account-manager exports & flat objects)
 * 2. Delimited lines (`----`, `|`, `\t`, or multi-space):
 *    - 5+ columns (kiro-account-manager卡密): email----password----refreshToken----clientId----clientSecret[----provider][----region]
 *    - 3-4 columns: refreshToken----clientId----clientSecret[----region]
 *    - 1-2 columns (Social / bare token): [email----]refreshToken
 */
export function parseKiroOidcBatchInput(
  raw: string,
  defaults: KiroOidcBatchDefaults,
): ParsedKiroOidcBatchEntry[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];

  // 1. Try JSON object or array
  if (trimmed.startsWith('[') || trimmed.startsWith('{')) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      const list = Array.isArray(parsed)
        ? parsed
        : parsed &&
            typeof parsed === 'object' &&
            Array.isArray((parsed as Record<string, unknown>).accounts)
          ? ((parsed as Record<string, unknown>).accounts as unknown[])
          : [parsed];
      const entries = list
        .map((item) => parseJsonOidcItem(item, defaults))
        .filter((entry): entry is ParsedKiroOidcBatchEntry => entry !== null);
      if (entries.length > 0) {
        return entries;
      }
    } catch {
      // A broken JSON export is not a bare Social refresh token.
    }
    return [];
  }

  // 2. Line-based parsing
  const lines = trimmed
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith('#') && !line.startsWith('//'));

  const results: ParsedKiroOidcBatchEntry[] = [];
  for (const line of lines) {
    const parts = splitKiroCredentialLine(line);
    if (parts.length === 0) continue;

    // 5+ columns: kiro-account-manager卡密 format
    // email ---- password ---- refreshToken ---- clientId ---- clientSecret [---- provider] [---- region]
    if (parts.length >= 5) {
      const label = asNonEmptyString(parts[0]);
      const refreshToken = asNonEmptyString(parts[2]);
      if (!refreshToken) continue;
      const clientId = asNonEmptyString(parts[3]);
      const clientSecret = asNonEmptyString(parts[4]);
      const col5 = asNonEmptyString(parts[5]);
      const col6 = asNonEmptyString(parts[6]);
      const rawProvider = col5 && !isLikelyRegion(col5) ? col5 : undefined;
      const region =
        (col6 && isLikelyRegion(col6) ? col6 : undefined) ||
        (col5 && isLikelyRegion(col5) ? col5 : undefined) ||
        defaults.region ||
        'us-east-1';

      const { loginType, socialProvider } = inferLoginTypeAndProvider(
        undefined,
        rawProvider,
        clientId,
        clientSecret,
        defaults,
      );

      results.push({
        input: {
          refreshToken,
          clientId: loginType === 'social' ? undefined : clientId,
          clientSecret: loginType === 'social' ? undefined : clientSecret,
          region,
          loginType,
          socialProvider,
          label,
        },
        rawSource: line,
      });
      continue;
    }

    // 3-4 columns: refreshToken ---- clientId ---- clientSecret [---- region | provider]
    if (parts.length >= 3) {
      const refreshToken = asNonEmptyString(parts[0]);
      const clientId = asNonEmptyString(parts[1]);
      const clientSecret = asNonEmptyString(parts[2]);
      if (!refreshToken) continue;
      const extra = asNonEmptyString(parts[3]);
      const region = extra && isLikelyRegion(extra) ? extra : defaults.region || 'us-east-1';
      const rawProvider = extra && !isLikelyRegion(extra) ? extra : undefined;
      const { loginType, socialProvider } = inferLoginTypeAndProvider(
        undefined,
        rawProvider,
        clientId,
        clientSecret,
        defaults,
      );

      results.push({
        input: {
          refreshToken,
          clientId: loginType === 'social' ? undefined : clientId,
          clientSecret: loginType === 'social' ? undefined : clientSecret,
          region,
          loginType,
          socialProvider,
        },
        rawSource: line,
      });
      continue;
    }

    // 2 columns: email ---- refreshToken (Social)
    if (parts.length === 2) {
      const first = asNonEmptyString(parts[0]);
      const second = asNonEmptyString(parts[1]);
      if (!second) continue;
      const isFirstEmail = Boolean(first && first.includes('@'));
      const refreshToken = isFirstEmail ? second : first || second;
      const label = isFirstEmail ? first : undefined;
      results.push({
        input: {
          refreshToken,
          region: defaults.region || 'us-east-1',
          loginType: 'social',
          socialProvider: defaults.socialProvider,
          label,
        },
        rawSource: line,
      });
      continue;
    }

    // 1 column: bare Refresh Token (Social)
    const token = asNonEmptyString(parts[0]);
    if (token) {
      results.push({
        input: {
          refreshToken: token,
          region: defaults.region || 'us-east-1',
          loginType: 'social',
          socialProvider: defaults.socialProvider,
        },
        rawSource: line,
      });
    }
  }

  return results;
}

/**
 * Extracts clean `x-amz-sso_authn` bearer tokens from single or multi-line input.
 * Strips optional `x-amz-sso_authn=` prefix, trailing cookie attributes (`; Path=...`),
 * quotes, comment lines (`#`), and duplicates.
 */
export function parseKiroSsoTokenBatchInput(raw: string): string[] {
  const seen = new Set<string>();
  const tokens: string[] = [];

  for (const rawLine of raw.split(/\r?\n/)) {
    let line = rawLine.trim();
    if (!line || line.startsWith('#') || line.startsWith('//')) continue;

    line = line.replace(/^cookie\s*[:=]\s*/i, '');
    const cookie = line.split(';').find((part) => /^\s*x-amz-sso_authn\s*=/i.test(part));
    line = cookie ? cookie.slice(cookie.indexOf('=') + 1).trim() : line.split(';')[0].trim();

    line = line.replace(/^["']+|["']+$/g, '').trim();
    if (!line || seen.has(line)) continue;
    seen.add(line);
    tokens.push(line);
  }

  return tokens;
}

export function maskKiroSecret(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return '-';
  if (trimmed.length <= 12) {
    return `${trimmed.slice(0, 3)}***${trimmed.slice(-2)}`;
  }
  return `${trimmed.slice(0, 8)}...${trimmed.slice(-6)}`;
}
