export type DeepSeekAuthMode = 'oauth' | 'api_key';

export interface DeepSeekWallet {
  currency: string;
  balance: string;
}

export interface DeepSeekAccount {
  id: string;
  email: string;
  uid?: string | null;
  nickname?: string | null;
  contact?: string | null;
  avatar_url?: string | null;
  auth_mode: DeepSeekAuthMode | string;

  access_token: string;
  issuer?: string | null;
  api_base_url?: string | null;

  wallets?: DeepSeekWallet[];
  bonus_wallets?: DeepSeekWallet[];
  topped_up_wallets?: DeepSeekWallet[];
  is_available?: boolean | null;
  models?: string[];

  note?: string | null;
  tags?: string[] | null;

  status?: string | null;
  status_reason?: string | null;
  usage_url?: string | null;
  top_up_url?: string | null;
  quota_query_last_error?: string | null;
  quota_query_last_error_at?: number | null;
  usage_updated_at?: number | null;

  created_at: number;
  last_used: number;
  last_switched_at?: number | null;
}

export interface DeepSeekUsageSummary {
  inlineSuggestionsUsedPercent: number | null;
  chatMessagesUsedPercent: number | null;
  allowanceResetAt?: number | null;
}

const CURRENCY_SYMBOL: Record<string, string> = {
  CNY: '¥',
  USD: '$',
};

export function formatDeepSeekWallet(wallet: DeepSeekWallet): string {
  const num = Number(wallet.balance);
  const formatted = Number.isFinite(num) ? num.toFixed(2) : wallet.balance;
  const symbol = CURRENCY_SYMBOL[wallet.currency.toUpperCase()];
  return symbol ? `${symbol}${formatted}` : `${formatted} ${wallet.currency}`;
}

export function formatDeepSeekWalletsSummary(wallets?: DeepSeekWallet[] | null): string {
  if (!wallets || wallets.length === 0) return '';
  return wallets.map(formatDeepSeekWallet).join(' · ');
}

export function getDeepSeekPrimaryBalanceAmount(account: DeepSeekAccount): number {
  const list = [...(account.wallets ?? []), ...(account.bonus_wallets ?? [])];
  let total = 0;
  for (const w of list) {
    const val = Number(w.balance);
    if (!Number.isFinite(val) || val <= 0) continue;
    // Normalize USD roughly to CNY scale solely for relative sorting
    total += w.currency.toUpperCase() === 'USD' ? val * 7.2 : val;
  }
  return total;
}

export function isDeepSeekApiKeyAccount(account: DeepSeekAccount): boolean {
  return String(account.auth_mode || '').toLowerCase() === 'api_key';
}

export function getDeepSeekAccountDisplayEmail(account: DeepSeekAccount): string {
  const candidates = [account.nickname, account.contact, account.email, account.uid, account.id];
  for (const item of candidates) {
    if (typeof item === 'string' && item.trim()) {
      return item.trim();
    }
  }
  return account.id;
}

export function getDeepSeekAccountSubtitle(account: DeepSeekAccount): string | null {
  const primary = getDeepSeekAccountDisplayEmail(account);
  const secondary = [account.contact, account.email, account.api_base_url].find(
    (v) => typeof v === 'string' && v.trim() && v.trim() !== primary,
  );
  return secondary?.trim() || null;
}

export function getDeepSeekPlanBadge(account: DeepSeekAccount): string {
  return isDeepSeekApiKeyAccount(account) ? 'API Key' : 'OAuth';
}

export function getDeepSeekStatusTone(
  account: DeepSeekAccount,
): 'normal' | 'warning' | 'error' | 'neutral' {
  const status = String(account.status || '').toLowerCase();
  if (status === 'expired' || status === 'error') return 'error';
  if (status === 'insufficient' || account.is_available === false) return 'warning';
  if (status === 'normal' || account.is_available === true) return 'normal';
  return 'neutral';
}

export function getDeepSeekUsage(_account: DeepSeekAccount): DeepSeekUsageSummary {
  return {
    inlineSuggestionsUsedPercent: null,
    chatMessagesUsedPercent: null,
    allowanceResetAt: null,
  };
}

export function extractDeepSeekTokensFromInput(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];

  const tokens: string[] = [];
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      const collect = (val: unknown) => {
        if (typeof val === 'string' && val.trim()) {
          tokens.push(val.trim());
        } else if (Array.isArray(val)) {
          val.forEach(collect);
        } else if (val && typeof val === 'object') {
          const obj = val as Record<string, unknown>;
          const tok = obj.access_token ?? obj.api_key ?? obj.apiKey ?? obj.token;
          if (typeof tok === 'string' && tok.trim()) {
            tokens.push(tok.trim());
          }
          if (Array.isArray(obj.accounts)) {
            obj.accounts.forEach(collect);
          }
        }
      };
      collect(parsed);
    } catch {
      // fall through to line-based extraction
    }
  }

  if (tokens.length === 0) {
    for (const line of trimmed.split(/\r?\n/)) {
      const clean = line.trim();
      if (!clean || clean.startsWith('#')) continue;
      // Support optional "label----sk-..." or raw token per line
      const parts = clean.includes('----') ? clean.split('----') : [clean];
      const candidate = parts[parts.length - 1]?.trim();
      if (candidate && !/\s/.test(candidate) && candidate.length >= 10) {
        tokens.push(candidate);
      }
    }
  }

  return Array.from(new Set(tokens));
}
