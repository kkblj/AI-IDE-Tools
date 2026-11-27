import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Info } from 'lucide-react';
import { useCodexPelicanStore } from '../../../stores/useCodexPelicanStore';
import { useAccountStore } from '../../../stores/useAccountStore';
import { useClaudeAccountStore } from '../../../stores/useClaudeAccountStore';
import { useGrokAccountStore } from '../../../stores/useGrokAccountStore';
import { useZcodeAccountStore } from '../../../stores/useZcodeAccountStore';
import { useWorkbuddyAccountStore } from '../../../stores/useWorkbuddyAccountStore';
import { useCodebuddyCnAccountStore } from '../../../stores/useCodebuddyCnAccountStore';
import { useCodebuddyAccountStore } from '../../../stores/useCodebuddyAccountStore';
import { useWorkbuddyAiAccountStore } from '../../../stores/useWorkbuddyAiAccountStore';
import { useGitHubCopilotAccountStore } from '../../../stores/useGitHubCopilotAccountStore';
import { useDeepSeekAccountStore } from '../../../stores/useDeepSeekAccountStore';
import { useKiroAccountStore } from '../../../stores/useKiroAccountStore';
import { useZedAccountStore } from '../../../stores/useZedAccountStore';
import { useMinimaxCodeAccountStore } from '../../../stores/useMinimaxCodeAccountStore';
import { listAccounts as listCliAccounts } from '../../../services/cliAccountService';
import { isCliPlatform, type CliAccount } from '../../../types/cliAccounts';
import { listPelicanPlatformModels } from '../../../services/codexPelicanService';
import { getT3codeProviderWorkspace } from '../../../services/t3codeService';
import {
  CODEX_PELICAN_MAX_CONCURRENCY,
  pelicanPlatformLabel,
  pelicanSupportsDirectAccounts,
  type CodexPelicanWireApi,
  type PelicanModelOption,
  type PelicanPlatform,
} from '../../../types/codexPelican';
import type { T3CodeDriverKind, T3CodeProviderWorkspaceView } from '../../../types/t3code';
import { SingleSelectDropdown } from '../../SingleSelectDropdown';
import { ModalErrorMessage, useModalErrorState } from '../../ModalErrorMessage';
import { PelicanProviderSetup } from './PelicanProviderSetup';
import { PelicanReference } from './PelicanReference';
import {
  PELICAN_BENCHMARKS,
  PELICAN_BENCHMARK_IDS,
  pelicanBenchmark,
  pelicanBenchmarkLabel,
  type PelicanBenchmark,
} from './pelicanBenchmarks';
import { defaultPelicanConcurrency, parsePelicanConcurrency } from './pelicanSetupModel';
import { pelicanError } from './pelicanUtils';

interface PlatformAccountChoice {
  id: string;
  email: string;
  context: string[];
  plan?: string | null;
  tags?: string[] | null;
}

const SUPPORTED_T3_DRIVERS = new Set<T3CodeDriverKind>([
  'codex',
  'antigravity',
  'claudeAgent',
  'grok',
  'workbuddy',
  'workbuddy_ai',
  'codebuddy',
  'codebuddy_cn',
]);

function t3DriverLabel(driver: T3CodeDriverKind): string {
  switch (driver) {
    case 'codex': return 'Codex';
    case 'antigravity': return 'Antigravity';
    case 'claudeAgent': return 'Claude';
    case 'grok': return 'Grok';
    case 'workbuddy': return 'WorkBuddy';
    case 'workbuddy_ai': return 'WorkBuddy AI';
    case 'codebuddy': return 'CodeBuddy';
    case 'codebuddy_cn': return 'CodeBuddy CN';
    default: return driver;
  }
}

function usePlatformAccountChoices(platform: PelicanPlatform): {
  choices: PlatformAccountChoice[];
  excludedCount: number;
  loading: boolean;
} {
  const antigravityAccounts = useAccountStore((state) => state.accounts);
  const claudeAccounts = useClaudeAccountStore((state) => state.accounts);
  const grokAccounts = useGrokAccountStore((state) => state.accounts);
  const zcodeAccounts = useZcodeAccountStore((state) => state.accounts);
  const workbuddyAccounts = useWorkbuddyAccountStore((state) => state.accounts);
  const codebuddyCnAccounts = useCodebuddyCnAccountStore((state) => state.accounts);
  const codebuddyAccounts = useCodebuddyAccountStore((state) => state.accounts);
  const workbuddyAiAccounts = useWorkbuddyAiAccountStore((state) => state.accounts);
  const copilotAccounts = useGitHubCopilotAccountStore((state) => state.accounts);
  const deepseekAccounts = useDeepSeekAccountStore((state) => state.accounts);
  const kiroAccounts = useKiroAccountStore((state) => state.accounts);
  const zedAccounts = useZedAccountStore((state) => state.accounts);
  const minimaxAccounts = useMinimaxCodeAccountStore((state) => state.accounts);

  const [t3Workspace, setT3Workspace] = useState<T3CodeProviderWorkspaceView | null>(null);
  const [cliAccounts, setCliAccounts] = useState<CliAccount[]>([]);

  useEffect(() => {
    if (!isCliPlatform(platform)) return;
    let disposed = false;
    void listCliAccounts(platform)
      .then((state) => { if (!disposed) setCliAccounts(state.accounts); })
      .catch(() => { if (!disposed) setCliAccounts([]); });
    return () => { disposed = true; };
  }, [platform]);
  const [t3Loading, setT3Loading] = useState(false);

  useEffect(() => {
    let disposed = false;
    if (platform === 'antigravity' && antigravityAccounts.length === 0) {
      void useAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'claude' && claudeAccounts.length === 0) {
      void useClaudeAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'grok' && grokAccounts.length === 0) {
      void useGrokAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'zcode' && zcodeAccounts.length === 0) {
      void useZcodeAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'workbuddy' && workbuddyAccounts.length === 0) {
      void useWorkbuddyAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'codebuddy_cn' && codebuddyCnAccounts.length === 0) {
      void useCodebuddyCnAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'codebuddy' && codebuddyAccounts.length === 0) {
      void useCodebuddyAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'workbuddy_ai' && workbuddyAiAccounts.length === 0) {
      void useWorkbuddyAiAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'github_copilot' && copilotAccounts.length === 0) {
      void useGitHubCopilotAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'deepseek' && deepseekAccounts.length === 0) {
      void useDeepSeekAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'kiro' && kiroAccounts.length === 0) {
      void useKiroAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'zed' && zedAccounts.length === 0) {
      void useZedAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 'minimaxcode' && minimaxAccounts.length === 0) {
      void useMinimaxCodeAccountStore.getState().fetchAccounts().catch(() => {});
    } else if (platform === 't3code') {
      setT3Loading(true);
      void getT3codeProviderWorkspace(null)
        .then((ws) => { if (!disposed) setT3Workspace(ws); })
        .catch(() => { if (!disposed) setT3Workspace(null); })
        .finally(() => { if (!disposed) setT3Loading(false); });
    }
    return () => { disposed = true; };
  }, [
    platform,
    antigravityAccounts.length,
    claudeAccounts.length,
    grokAccounts.length,
    zcodeAccounts.length,
    workbuddyAccounts.length,
    codebuddyCnAccounts.length,
    codebuddyAccounts.length,
    workbuddyAiAccounts.length,
    copilotAccounts.length,
    deepseekAccounts.length,
    kiroAccounts.length,
    zedAccounts.length,
    minimaxAccounts.length,
  ]);

  return useMemo(() => {
    switch (platform) {
      case 'antigravity':
        return {
          choices: antigravityAccounts.map((a) => ({
            id: a.id,
            email: a.email || a.id,
            context: [a.name].filter((v): v is string => Boolean(v && v !== a.email)),
            plan: a.quota?.subscription_tier ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'claude': {
        const eligible = claudeAccounts.filter(
          (a) => a.auth_mode !== 'desktop_oauth' && a.auth_mode !== 'desktop_o_auth',
        );
        return {
          choices: eligible.map((a) => ({
            id: a.id,
            email: a.email || a.id,
            context: [a.api_provider_name, a.organization_name, a.auth_mode].filter(
              (v): v is string => Boolean(v && v !== a.email),
            ),
            plan: a.plan_type ?? a.auth_mode ?? null,
            tags: a.tags,
          })),
          excludedCount: claudeAccounts.length - eligible.length,
          loading: false,
        };
      }
      case 'grok':
        return {
          choices: grokAccounts.map((a) => ({
            id: a.id,
            email: a.email || a.id,
            context: [a.auth_mode, a.api_model].filter((v): v is string => Boolean(v)),
            plan: a.quota?.subscriptionTier ?? a.auth_mode ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'zcode':
        return {
          choices: zcodeAccounts.map((a) => ({
            id: a.id,
            email: a.display_name || a.email || a.id,
            context: [a.provider, a.auth_mode].filter((v): v is string => Boolean(v)),
            plan: a.plan_type ?? a.provider ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'workbuddy':
        return {
          choices: workbuddyAccounts.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: a.nickname && a.email && a.nickname !== a.email ? [a.email] : [],
            plan: a.plan_type ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'codebuddy_cn':
        return {
          choices: codebuddyCnAccounts.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: a.nickname && a.email && a.nickname !== a.email ? [a.email] : [],
            plan: a.plan_type ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'codebuddy':
        return {
          choices: codebuddyAccounts.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: a.nickname && a.email && a.nickname !== a.email ? [a.email] : [],
            plan: a.plan_type ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'workbuddy_ai':
        return {
          choices: workbuddyAiAccounts.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: a.nickname && a.email && a.nickname !== a.email ? [a.email] : [],
            plan: a.plan_type ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'github_copilot':
        return {
          choices: copilotAccounts.map((a) => ({
            id: a.id,
            email: a.github_email || a.github_login || a.id,
            context: a.github_email && a.github_login && a.github_email !== a.github_login ? [a.github_login] : [],
            plan: a.copilot_plan ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'gemini':
      case 'opencode':
      case 'openclaw':
      case 'hermes':
      case 'kimi':
      case 'pi':
      case 'omp':
        return {
          choices: cliAccounts.map((a) => ({
            id: a.id,
            email: a.name || a.id,
            context: [a.credentialStatus === 'pending' ? '待登录' : ''].filter(Boolean),
            plan: a.source === 'api_key' ? 'API Key' : null,
            tags: null,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'zed':
        return {
          choices: zedAccounts.map((a) => ({
            id: a.id,
            email: a.display_name || a.github_login || a.id,
            context: [a.github_login].filter((v): v is string => Boolean(v && v !== a.display_name)),
            plan: a.plan_raw ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'minimaxcode':
        return {
          choices: minimaxAccounts.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: a.nickname && a.email && a.nickname !== a.email ? [a.email] : [],
            plan: a.plan_type ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'kiro':
        return {
          choices: kiroAccounts.map((a) => ({
            id: a.id,
            email: a.email || a.id,
            context: [a.login_provider].filter((v): v is string => Boolean(v)),
            plan: a.plan_name ?? null,
            tags: a.tags,
          })),
          excludedCount: 0,
          loading: false,
        };
      case 'deepseek': {
        const eligible = deepseekAccounts.filter(
          (a) => String(a.auth_mode || '').toLowerCase() === 'api_key',
        );
        return {
          choices: eligible.map((a) => ({
            id: a.id,
            email: a.nickname || a.email || a.id,
            context: [a.api_base_url, a.note].filter((v): v is string => Boolean(v)),
            plan: 'API Key',
            tags: a.tags,
          })),
          excludedCount: deepseekAccounts.length - eligible.length,
          loading: false,
        };
      }
      case 't3code': {
        if (!t3Workspace) return { choices: [], excludedCount: 0, loading: t3Loading };
        const seen = new Set<string>();
        const list: PlatformAccountChoice[] = [];
        for (const inst of t3Workspace.providerInstances) {
          if (!SUPPORTED_T3_DRIVERS.has(inst.driver) || !inst.boundAccountId || inst.boundIsApiService) continue;
          const compositeId = `t3code__${inst.driver}__${inst.boundAccountId}`;
          if (seen.has(compositeId)) continue;
          seen.add(compositeId);
          list.push({
            id: compositeId,
            email: `[${t3DriverLabel(inst.driver)}] ${inst.boundAccountEmail || inst.displayName || inst.boundAccountId}`,
            context: [inst.displayName].filter((v): v is string => Boolean(v && v !== inst.boundAccountEmail)),
            plan: inst.boundAccountPlan ?? null,
            tags: null,
          });
        }
        return { choices: list, excludedCount: 0, loading: t3Loading };
      }
      default:
        return { choices: [], excludedCount: 0, loading: false };
    }
  }, [
    platform,
    antigravityAccounts,
    claudeAccounts,
    grokAccounts,
    zcodeAccounts,
    workbuddyAccounts,
    codebuddyCnAccounts,
    codebuddyAccounts,
    workbuddyAiAccounts,
    copilotAccounts,
    deepseekAccounts,
    kiroAccounts,
    zedAccounts,
    minimaxAccounts,
    cliAccounts,
    t3Workspace,
    t3Loading,
  ]);
}

export function PelicanPlatformSetup({
  platform,
  mask,
}: {
  platform: PelicanPlatform;
  mask: (value: string) => string;
}) {
  const { t } = useTranslation();
  const supportsDirect = pelicanSupportsDirectAccounts(platform);
  const sourceMode = useCodexPelicanStore((state) => state.sourceMode);
  const setSourceMode = useCodexPelicanStore((state) => state.setSourceMode);
  const providerTargets = useCodexPelicanStore((state) => state.providerTargets);
  const customEndpoint = useCodexPelicanStore((state) => state.customEndpoint);
  const updateCustomEndpoint = useCodexPelicanStore((state) => state.updateCustomEndpoint);
  const initialIds = useCodexPelicanStore((state) => state.selectedAccountIds);
  const starting = useCodexPelicanStore((state) => state.starting);
  const draft = useCodexPelicanStore((state) => state.draft);
  const updateDraft = useCodexPelicanStore((state) => state.updateDraft);

  const effectiveMode = !supportsDirect && sourceMode === 'accounts' ? 'custom' : sourceMode;
  const providerMode = effectiveMode === 'providers';
  const customMode = effectiveMode === 'custom';

  const { choices, excludedCount, loading: loadingAccounts } = usePlatformAccountChoices(platform);
  const [selected, setSelected] = useState<Set<string>>(() => new Set(initialIds));
  const [concurrency, setConcurrency] = useState(() =>
    String(effectiveMode === 'accounts' ? defaultPelicanConcurrency(initialIds.length || 1) : draft.concurrency),
  );
  const concurrencyManuallyEdited = useRef(false);
  const [search, setSearch] = useState('');
  const [modelOptions, setModelOptions] = useState<PelicanModelOption[]>([]);
  const [providersValid, setProvidersValid] = useState(true);
  const [localBusy, setBusy] = useState(false);
  const [fieldError, setFieldError] = useState<string | null>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const error = useModalErrorState();
  const busy = localBusy || starting;

  useEffect(() => {
    setSelected(new Set(initialIds));
  }, [platform, initialIds]);

  const selectedIds = useMemo(
    () => choices.filter((choice) => selected.has(choice.id)).map((choice) => choice.id),
    [choices, selected],
  );

  useEffect(() => {
    if (effectiveMode !== 'accounts') return;
    if (!concurrencyManuallyEdited.current && selectedIds.length > 0) {
      setConcurrency(String(defaultPelicanConcurrency(selectedIds.length)));
    }
  }, [selectedIds.length, effectiveMode]);

  const firstAccountId = selectedIds[0] ?? choices[0]?.id;
  useEffect(() => {
    if (!supportsDirect || effectiveMode !== 'accounts') {
      setModelOptions([]);
      return;
    }
    let disposed = false;
    void listPelicanPlatformModels(platform, firstAccountId)
      .then((list) => {
        if (disposed) return;
        setModelOptions(list);
        const current = useCodexPelicanStore.getState().draft.model;
        if (list.length > 0 && !list.some((item) => item.id === current)) {
          const next = list.find((item) => item.recommended) ?? list[0];
          updateDraft({ model: next.id });
        }
      })
      .catch(() => {
        if (!disposed) setModelOptions([]);
      });
    return () => { disposed = true; };
  }, [platform, firstAccountId, supportsDirect, effectiveMode]);

  const { model, prompt, effort } = draft;
  const setModel = (next: string) => updateDraft({ model: next });
  const setPrompt = (next: string) => updateDraft({ prompt: next });
  const setEffort = (next: string) => updateDraft({ effort: next });

  const query = search.trim().toLowerCase();
  const filtered = choices.filter((choice) =>
    [choice.email, ...choice.context, choice.plan ?? '', ...(choice.tags ?? [])]
      .join(' ')
      .toLowerCase()
      .includes(query),
  );

  const fieldChanged = () => { setFieldError(null); error.clear(); };
  const failField = (field: string) => {
    setFieldError(field);
    requestAnimationFrame(() =>
      formRef.current?.querySelector<HTMLElement>(`[data-field="${field}"]`)?.focus(),
    );
  };

  const showEffort =
    (effectiveMode === 'accounts' && (platform === 'grok' || platform === 't3code'))
    || (customMode && customEndpoint.wireApi === 'responses')
    || providerMode;

  const submit = async () => {
    if (busy) return;
    error.clear();
    setFieldError(null);
    if (!providerMode && !model.trim()) return failField('model');
    if (providerMode && (!providerTargets.length || !providersValid)) return failField('providers');
    if (customMode) {
      try {
        const parsed = new URL(customEndpoint.baseUrl.trim());
        if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return failField('baseUrl');
      } catch {
        return failField('baseUrl');
      }
    }
    const parsedConcurrency = parsePelicanConcurrency(concurrency);
    if (parsedConcurrency == null) return failField('concurrency');
    if (!prompt.trim()) return failField('prompt');
    if (effectiveMode === 'accounts' && !selectedIds.length) return failField('accounts');
    setBusy(true);
    try {
      await useCodexPelicanStore.getState().start({
        platform,
        accountIds: effectiveMode === 'accounts' ? selectedIds : [],
        ...(providerMode ? { providerTargets } : {}),
        ...(customMode ? { customEndpoint: { ...customEndpoint, baseUrl: customEndpoint.baseUrl.trim() } } : {}),
        prompt,
        model: providerMode ? providerTargets[0].model.trim() : model.trim(),
        effort,
        concurrency: parsedConcurrency,
      });
    } catch (cause) {
      error.set(pelicanError(cause, t));
    } finally {
      setBusy(false);
    }
  };

  const currentBenchmark = pelicanBenchmark(prompt);
  const benchmarkOptions = PELICAN_BENCHMARK_IDS.map((value) => ({
    value,
    label: pelicanBenchmarkLabel(value, t),
  }));
  if (!PELICAN_BENCHMARK_IDS.includes(currentBenchmark)) {
    benchmarkOptions.splice(benchmarkOptions.length - 1, 0, {
      value: currentBenchmark,
      label: `${pelicanBenchmarkLabel(currentBenchmark, t)} · ${t('pelican.legacyCase')}`,
    });
  }

  return (
    <form className="pelican-setup" ref={formRef} onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      <p className="pelican-muted">{t('pelican.description')}</p>
      <p className="pelican-muted">{t('pelican.scoringHint')}</p>

      {!supportsDirect && (
        <div className="pelican-info-banner" role="note">
          <Info size={16} />
          <span>
            {t('pelican.privateProtocolNotice', {
              platform: pelicanPlatformLabel(platform),
              defaultValue:
                '{{platform}} 客户端采用私有协议且未开放无头直连推理接口（为避免账号风控不做逆向模拟）。您可直接使用下方的「自定义兼容端点」或「已保存模型供应商」运行同款账号测智题库与评分。',
            })}
          </span>
        </div>
      )}

      <div className="pelican-mode-switch" role="tablist" aria-label={t('pelican.sourceMode', '测试通道')}>
        {supportsDirect && (
          <button
            type="button"
            role="tab"
            aria-selected={effectiveMode === 'accounts'}
            className={`btn pelican-tab${effectiveMode === 'accounts' ? ' is-active' : ''}`}
            disabled={busy}
            onClick={() => { setSourceMode('accounts'); fieldChanged(); }}
          >
            {t('pelican.modePlatformAccounts', {
              platform: pelicanPlatformLabel(platform),
              defaultValue: '{{platform}} 账号直连',
            })}
          </button>
        )}
        <button
          type="button"
          role="tab"
          aria-selected={customMode}
          className={`btn pelican-tab${customMode ? ' is-active' : ''}`}
          disabled={busy}
          onClick={() => { setSourceMode('custom'); fieldChanged(); }}
        >
          {t('pelican.modeCustomEndpoint', '自定义兼容端点')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={providerMode}
          className={`btn pelican-tab${providerMode ? ' is-active' : ''}`}
          disabled={busy}
          onClick={() => { setSourceMode('providers'); fieldChanged(); }}
        >
          {t('pelican.modeSavedProviders', '已保存模型供应商')}
        </button>
      </div>

      <label>
        {t('pelican.benchmark')}
        <SingleSelectDropdown
          value={currentBenchmark}
          ariaLabel={t('pelican.benchmark')}
          disabled={busy}
          options={benchmarkOptions}
          onChange={(value) => {
            setPrompt(PELICAN_BENCHMARKS[value as PelicanBenchmark]);
            fieldChanged();
          }}
        />
      </label>

      <label>
        {t('pelican.prompt')}
        <textarea
          data-field="prompt"
          value={prompt}
          rows={4}
          maxLength={100000}
          disabled={busy}
          aria-invalid={fieldError === 'prompt'}
          onChange={(event) => { setPrompt(event.target.value); fieldChanged(); }}
        />
      </label>
      {fieldError === 'prompt' && <span className="pelican-field-error" role="alert">{t('pelican.required')}</span>}
      <PelicanReference prompt={prompt} />

      <div className="pelican-fields">
        {!providerMode && (
          <label>
            {t('pelican.model')}
            <input
              data-field="model"
              value={model}
              maxLength={128}
              disabled={busy}
              aria-invalid={fieldError === 'model'}
              onChange={(event) => { setModel(event.target.value); fieldChanged(); }}
            />
            {fieldError === 'model' && <span className="pelican-field-error" role="alert">{t('pelican.required')}</span>}
            {modelOptions.length > 0 && (
              <SingleSelectDropdown
                value={modelOptions.find((opt) => opt.id === model)?.id ?? ''}
                options={modelOptions.map((opt) => ({ value: opt.id, label: opt.label }))}
                placeholder={t('pelican.model')}
                ariaLabel={t('pelican.model')}
                disabled={busy}
                onChange={(id) => {
                  if (id) {
                    setModel(id);
                    fieldChanged();
                  }
                }}
              />
            )}
          </label>
        )}

        {showEffort && (
          <label>
            {t('pelican.effort')}
            <SingleSelectDropdown
              value={effort}
              ariaLabel={t('pelican.effort')}
              disabled={busy}
              options={['low', 'medium', 'high', 'xhigh', 'max', 'ultra'].map((value) => ({
                value,
                label: t(`codex.wakeup.reasoningEfforts.${value}`),
              }))}
              onChange={(value) => { setEffort(value); fieldChanged(); }}
            />
          </label>
        )}

        <label>
          {t('pelican.concurrency')}
          <input
            data-field="concurrency"
            type="text"
            inputMode="numeric"
            value={concurrency}
            maxLength={8}
            placeholder={`1–${CODEX_PELICAN_MAX_CONCURRENCY}`}
            disabled={busy}
            aria-invalid={fieldError === 'concurrency'}
            onChange={(event) => {
              concurrencyManuallyEdited.current = true;
              setConcurrency(event.target.value);
              fieldChanged();
            }}
          />
          {fieldError === 'concurrency' && (
            <span className="pelican-field-error" role="alert">{t('pelican.error.invalidConcurrency')}</span>
          )}
        </label>
      </div>

      <p className="pelican-muted">{t('pelican.deliveryHelp')}</p>

      {providerMode ? (
        <PelicanProviderSetup
          busy={busy}
          invalid={fieldError === 'providers'}
          mask={mask}
          onValidChange={setProvidersValid}
          onChange={fieldChanged}
        />
      ) : customMode ? (
        <div className="pelican-custom-endpoint-grid">
          <label>
            {t('pelican.customEndpointUrl', '接口地址 (Base URL)')}
            <input
              data-field="baseUrl"
              type="url"
              placeholder="https://api.openai.com/v1"
              value={customEndpoint.baseUrl}
              disabled={busy}
              aria-invalid={fieldError === 'baseUrl'}
              onChange={(event) => { updateCustomEndpoint({ baseUrl: event.target.value }); fieldChanged(); }}
            />
            {fieldError === 'baseUrl' && (
              <span className="pelican-field-error" role="alert">
                {t('pelican.error.invalidEndpoint', '请输入有效的 http:// 或 https:// 接口地址')}
              </span>
            )}
          </label>

          <label>
            {t('pelican.customEndpointKey', 'API Key（仅本次内存使用，不写入历史库）')}
            <input
              data-field="apiKey"
              type="password"
              autoComplete="off"
              placeholder="sk-..."
              value={customEndpoint.apiKey}
              disabled={busy}
              onChange={(event) => { updateCustomEndpoint({ apiKey: event.target.value }); fieldChanged(); }}
            />
          </label>

          <label>
            {t('pelican.customEndpointProtocol', '协议类型')}
            <SingleSelectDropdown
              value={customEndpoint.wireApi}
              ariaLabel={t('pelican.customEndpointProtocol', '协议类型')}
              disabled={busy}
              options={[
                { value: 'chat_completions', label: 'OpenAI Chat Completions (/chat/completions)' },
                { value: 'responses', label: 'OpenAI Responses (/responses)' },
                { value: 'anthropic', label: 'Anthropic Messages (/v1/messages)' },
              ]}
              onChange={(value) => {
                const wireApi = value as CodexPelicanWireApi;
                updateCustomEndpoint({
                  wireApi,
                  authScheme: wireApi === 'anthropic' ? 'x-api-key' : 'bearer',
                });
                fieldChanged();
              }}
            />
          </label>

          <label>
            {t('pelican.customEndpointAuth', '鉴权方式')}
            <SingleSelectDropdown
              value={customEndpoint.authScheme ?? (customEndpoint.wireApi === 'anthropic' ? 'x-api-key' : 'bearer')}
              ariaLabel={t('pelican.customEndpointAuth', '鉴权方式')}
              disabled={busy}
              options={[
                { value: 'bearer', label: 'Authorization: Bearer' },
                { value: 'x-api-key', label: 'x-api-key' },
              ]}
              onChange={(value) => {
                updateCustomEndpoint({ authScheme: value === 'x-api-key' ? 'x-api-key' : 'bearer' });
                fieldChanged();
              }}
            />
          </label>

          <label>
            {t('pelican.customEndpointLabel', '显示备注（可选）')}
            <input
              type="text"
              maxLength={80}
              placeholder={`${pelicanPlatformLabel(platform)} Relay`}
              value={customEndpoint.label}
              disabled={busy}
              onChange={(event) => { updateCustomEndpoint({ label: event.target.value }); fieldChanged(); }}
            />
          </label>
        </div>
      ) : (
        <>
          <div className="pelican-section-heading">
            <strong>{t('pelican.accounts')} ({selectedIds.length}/{choices.length})</strong>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={busy || !filtered.length}
              onClick={() => {
                const allSelected = filtered.every((choice) => selected.has(choice.id));
                setSelected((previous) => {
                  const next = new Set(previous);
                  filtered.forEach((choice) => (allSelected ? next.delete(choice.id) : next.add(choice.id)));
                  return next;
                });
                fieldChanged();
              }}
            >
              {t('common.selectAll')}
            </button>
          </div>
          <input
            type="search"
            value={search}
            placeholder={t('pelican.search')}
            aria-label={t('pelican.search')}
            onChange={(event) => setSearch(event.target.value)}
          />
          <div className="pelican-account-list" data-field="accounts" tabIndex={-1} aria-invalid={fieldError === 'accounts'}>
            {loadingAccounts && <p className="pelican-muted">{t('common.loading')}</p>}
            {!loadingAccounts && !choices.length && <p>{t('pelican.emptyAccounts')}</p>}
            {filtered.map((choice) => (
              <label className="pelican-account-choice" key={choice.id}>
                <input
                  type="checkbox"
                  checked={selected.has(choice.id)}
                  disabled={busy}
                  onChange={() => {
                    setSelected((previous) => {
                      const next = new Set(previous);
                      if (next.has(choice.id)) next.delete(choice.id);
                      else next.add(choice.id);
                      return next;
                    });
                    fieldChanged();
                  }}
                />
                <span className="pelican-account-identity">
                  <span>{mask(choice.email)}</span>
                  {choice.context.length > 0 && (
                    <small className="pelican-account-context">{choice.context.map(mask).join(' · ')}</small>
                  )}
                  {choice.tags?.length ? (
                    <small className="pelican-account-tags">{choice.tags.join(' · ')}</small>
                  ) : null}
                </span>
                {choice.plan && (
                  <span className="pelican-account-summary">
                    <span className="tier-badge">{choice.plan}</span>
                  </span>
                )}
              </label>
            ))}
          </div>
          {fieldError === 'accounts' && <span className="pelican-field-error" role="alert">{t('pelican.selectAccounts')}</span>}
          <p className="pelican-muted">
            {t('pelican.platformAccountHelp', {
              platform: pelicanPlatformLabel(platform),
              defaultValue: '测试将使用所选 {{platform}} 账号发送评测消息并消耗相应额度。',
            })}
            {excludedCount > 0 && ` ${t('pelican.excludedDesktopAccounts', {
              count: excludedCount,
              defaultValue: '已自动跳过 {{count}} 个仅桌面 Cookie 会话账号。',
            })}`}
          </p>
        </>
      )}

      <ModalErrorMessage message={error.message} scrollKey={error.scrollKey} />
      <div className="pelican-actions">
        <button className="btn btn-primary" type="submit" disabled={busy}>
          {t(busy ? 'common.loading' : 'pelican.start')}
        </button>
      </div>
    </form>
  );
}
