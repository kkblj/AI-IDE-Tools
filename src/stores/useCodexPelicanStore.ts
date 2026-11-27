import { create } from 'zustand';
import {
  CODEX_PELICAN_DEFAULT_MODEL,
  CODEX_PELICAN_DEFAULT_PROMPT,
  isPelicanRunning,
  normalizePelicanPlatform,
  pelicanDefaultModel,
  pelicanSupportsDirectAccounts,
  type CodexPelicanBatch,
  type CodexPelicanCustomEndpoint,
  type CodexPelicanProviderTarget,
  type CodexPelicanRequest,
  type PelicanPlatform,
} from '../types/codexPelican';
import * as service from '../services/codexPelicanService';

type View = 'setup' | 'results' | 'history';
type SourceMode = 'accounts' | 'providers' | 'custom';
type ActiveBatchMap = Partial<Record<PelicanPlatform, CodexPelicanBatch>>;

const DEFAULT_CUSTOM_ENDPOINT: CodexPelicanCustomEndpoint = {
  label: '',
  baseUrl: '',
  apiKey: '',
  wireApi: 'chat_completions',
  authScheme: 'bearer',
};

export function listActivePelicanBatches(map: ActiveBatchMap): CodexPelicanBatch[] {
  return Object.values(map)
    .filter((entry): entry is CodexPelicanBatch => Boolean(entry))
    .sort((left, right) => {
      const runningDelta = Number(isPelicanRunning(right)) - Number(isPelicanRunning(left));
      if (runningDelta !== 0) return runningDelta;
      return right.createdAt - left.createdAt;
    });
}

function mergeIntoActiveMap(
  current: ActiveBatchMap,
  incoming: CodexPelicanBatch,
  dismissedIds: ReadonlySet<string>,
): ActiveBatchMap {
  if (dismissedIds.has(incoming.id)) return current;
  const key = normalizePelicanPlatform(incoming.platform);
  const existing = current[key];
  if (!existing) return { ...current, [key]: incoming };
  if (existing.id === incoming.id) {
    return incoming.revision >= existing.revision ? { ...current, [key]: incoming } : current;
  }
  const existingRunning = isPelicanRunning(existing);
  const incomingRunning = isPelicanRunning(incoming);
  if (existingRunning && !incomingRunning) return current;
  if (incomingRunning && !existingRunning) return { ...current, [key]: incoming };
  return incoming.createdAt > existing.createdAt ? { ...current, [key]: incoming } : current;
}

function derivePrimaryActive(
  map: ActiveBatchMap,
  preferredBatchId: string | null,
  preferredPlatform: PelicanPlatform,
): CodexPelicanBatch | null {
  const list = listActivePelicanBatches(map);
  if (list.length === 0) return null;
  if (preferredBatchId) {
    const byId = list.find((entry) => entry.id === preferredBatchId);
    if (byId) return byId;
  }
  const byPlatform = map[preferredPlatform];
  if (byPlatform) return byPlatform;
  return list[0];
}

function removeFromActiveMap(current: ActiveBatchMap, batchId: string): ActiveBatchMap {
  let changed = false;
  const next: ActiveBatchMap = {};
  for (const [key, entry] of Object.entries(current) as [PelicanPlatform, CodexPelicanBatch | undefined][]) {
    if (!entry) continue;
    if (entry.id === batchId) {
      changed = true;
      continue;
    }
    next[key] = entry;
  }
  return changed ? next : current;
}

interface PelicanState {
  visible: boolean;
  view: View;
  platform: PelicanPlatform;
  activeByPlatform: ActiveBatchMap;
  active: CodexPelicanBatch | null;
  activatedBatchId: string | null;
  batch: CodexPelicanBatch | null;
  selectedAccountIds: string[];
  sourceMode: SourceMode;
  providerTargets: CodexPelicanProviderTarget[];
  customEndpoint: CodexPelicanCustomEndpoint;
  draft: Omit<CodexPelicanRequest, 'accountIds' | 'providerTargets' | 'platform' | 'customEndpoint'>;
  dismissedIds: Set<string>;
  starting: boolean;
  startingPlatform: PelicanPlatform | null;
  startSnapshots: Map<string, CodexPelicanBatch>;
  open: (accountIds?: string[]) => void;
  openForPlatform: (platform: PelicanPlatform, accountIds?: string[]) => void;
  openProviders: (targets: CodexPelicanProviderTarget[]) => void;
  setSourceMode: (mode: SourceMode) => void;
  setProviderTargets: (targets: CodexPelicanProviderTarget[]) => void;
  updateCustomEndpoint: (patch: Partial<CodexPelicanCustomEndpoint>) => void;
  updateDraft: (draft: Partial<PelicanState['draft']>) => void;
  editBatch: (batch: CodexPelicanBatch) => void;
  show: (view: View) => void;
  minimize: () => void;
  receive: (batch: CodexPelicanBatch, activate?: boolean) => void;
  syncActiveBatches: (batches: CodexPelicanBatch[]) => void;
  resumeBatch: (batch: CodexPelicanBatch) => void;
  start: (request: CodexPelicanRequest) => Promise<void>;
  showBatch: (batch: CodexPelicanBatch) => void;
  removeBatch: (batchId: string) => void;
  clearActiveBatches: () => void;
  dismiss: (batchId: string) => Promise<void>;
}

export const useCodexPelicanStore = create<PelicanState>((set, get) => ({
  visible: false,
  view: 'setup',
  platform: 'codex',
  activeByPlatform: {},
  active: null,
  activatedBatchId: null,
  batch: null,
  selectedAccountIds: [],
  sourceMode: 'accounts',
  providerTargets: [],
  customEndpoint: { ...DEFAULT_CUSTOM_ENDPOINT },
  draft: { prompt: CODEX_PELICAN_DEFAULT_PROMPT, model: CODEX_PELICAN_DEFAULT_MODEL, effort: 'medium', concurrency: 3 },
  dismissedIds: new Set(),
  starting: false,
  startingPlatform: null,
  startSnapshots: new Map(),
  open: (accountIds) => {
    const state = get();
    if (accountIds === undefined) {
      const target = state.active ?? listActivePelicanBatches(state.activeByPlatform)[0] ?? null;
      if (target) {
        set({
          visible: true,
          view: 'results',
          platform: normalizePelicanPlatform(target.platform),
          batch: target,
          active: target,
          activatedBatchId: target.id,
        });
        return;
      }
      set({ visible: true, view: 'setup', batch: null });
      return;
    }
    const codexActive = state.activeByPlatform.codex ?? null;
    const showResults = !!codexActive && (isPelicanRunning(codexActive) || state.startingPlatform === 'codex');
    if (showResults) {
      set({
        visible: true,
        view: 'results',
        platform: 'codex',
        batch: codexActive,
        active: codexActive,
        activatedBatchId: codexActive.id,
      });
      return;
    }
    const switchingPlatform = state.platform !== 'codex';
    set({
      visible: true,
      view: 'setup',
      batch: null,
      platform: 'codex',
      selectedAccountIds: accountIds,
      sourceMode: 'accounts',
      ...(switchingPlatform
        ? { draft: { ...state.draft, model: CODEX_PELICAN_DEFAULT_MODEL } }
        : {}),
    });
  },
  openForPlatform: (platform, accountIds) => {
    const normalized = normalizePelicanPlatform(platform);
    const state = get();
    const platformActive = state.activeByPlatform[normalized] ?? null;
    const showResults = !!platformActive && (isPelicanRunning(platformActive) || state.startingPlatform === normalized);
    if (showResults) {
      set({
        visible: true,
        view: 'results',
        platform: normalized,
        batch: platformActive,
        active: platformActive,
        activatedBatchId: platformActive.id,
      });
      return;
    }
    const previousPlatform = state.platform;
    const nextMode: SourceMode = pelicanSupportsDirectAccounts(normalized) ? 'accounts' : 'custom';
    set({
      visible: true,
      view: 'setup',
      batch: null,
      platform: normalized,
      selectedAccountIds: accountIds ?? [],
      sourceMode: nextMode,
      ...(previousPlatform !== normalized
        ? { draft: { ...state.draft, model: pelicanDefaultModel(normalized) } }
        : {}),
    });
  },
  openProviders: (targets) => {
    const state = get();
    const codexActive = state.activeByPlatform.codex ?? null;
    if (state.startingPlatform === 'codex' || isPelicanRunning(codexActive)) {
      set({
        visible: true,
        view: codexActive ? 'results' : state.view,
        platform: 'codex',
        batch: codexActive,
        ...(codexActive ? { active: codexActive, activatedBatchId: codexActive.id } : {}),
      });
      return;
    }
    set({
      visible: true,
      view: 'setup',
      batch: null,
      platform: 'codex',
      sourceMode: 'providers',
      providerTargets: targets.map((target) => ({ ...target })),
    });
  },
  setSourceMode: (sourceMode) => set({ sourceMode }),
  setProviderTargets: (providerTargets) => set({ providerTargets }),
  updateCustomEndpoint: (patch) => set((state) => ({ customEndpoint: { ...state.customEndpoint, ...patch } })),
  updateDraft: (draft) => set((state) => ({ draft: { ...state.draft, ...draft } })),
  editBatch: (batch) => {
    const state = get();
    const platform = normalizePelicanPlatform(batch.platform);
    const platformActive = state.activeByPlatform[platform] ?? null;
    if (state.startingPlatform === platform || isPelicanRunning(platformActive) || isPelicanRunning(batch)) return;
    const hasProviders = batch.items.some((item) => item.provider);
    const hasCustom = !!batch.customEndpoint;
    const sourceMode: SourceMode = hasProviders ? 'providers' : hasCustom ? 'custom' : 'accounts';
    set({
      visible: true,
      view: 'setup',
      batch: null,
      platform,
      selectedAccountIds: hasCustom ? [] : [...new Set(batch.items.map((item) => item.accountId))],
      sourceMode,
      providerTargets: batch.items.flatMap((item) => item.provider ? [{ providerId: item.provider.providerId, apiKeyId: item.provider.apiKeyId, model: item.provider.model }] : []),
      ...(batch.customEndpoint
        ? {
            customEndpoint: {
              label: batch.customEndpoint.label,
              baseUrl: batch.customEndpoint.baseUrl,
              apiKey: state.customEndpoint.baseUrl === batch.customEndpoint.baseUrl ? state.customEndpoint.apiKey : '',
              wireApi: (batch.customEndpoint.wireApi === 'responses' || batch.customEndpoint.wireApi === 'anthropic'
                ? batch.customEndpoint.wireApi : 'chat_completions'),
              authScheme: batch.customEndpoint.authScheme === 'x-api-key' ? 'x-api-key' : 'bearer',
            },
          }
        : {}),
      draft: { prompt: batch.prompt, model: batch.model, effort: batch.effort, concurrency: batch.concurrency },
    });
  },
  show: (view) => set((state) => {
    if (view === 'results') {
      const target =
        state.activeByPlatform[state.platform]
        ?? state.active
        ?? listActivePelicanBatches(state.activeByPlatform)[0]
        ?? null;
      return {
        visible: true,
        view,
        batch: target,
        ...(target ? { active: target, activatedBatchId: target.id, platform: normalizePelicanPlatform(target.platform) } : {}),
      };
    }
    return { visible: true, view };
  }),
  minimize: () => set({ visible: false }),
  receive: (batch, activate = true) => set((state) => {
    // A new batch can stream before its start invoke returns. Buffer those
    // revisions without letting them steal activation from the current batch.
    const pending = state.startSnapshots.get(batch.id);
    const startSnapshots = state.starting && (!pending || batch.revision >= pending.revision)
      ? new Map(state.startSnapshots).set(batch.id, batch) : state.startSnapshots;
    const activeByPlatform = activate
      ? mergeIntoActiveMap(state.activeByPlatform, batch, state.dismissedIds)
      : state.activeByPlatform;
    const active = activate
      ? derivePrimaryActive(activeByPlatform, state.activatedBatchId, state.platform)
      : state.active;
    return {
      startSnapshots,
      activeByPlatform,
      active,
      ...(state.batch?.id === batch.id && batch.revision >= state.batch.revision ? { batch } : {}),
    };
  }),
  syncActiveBatches: (batches) => set((state) => {
    let activeByPlatform = state.activeByPlatform;
    let nextBatch = state.batch;
    for (const incoming of batches) {
      activeByPlatform = mergeIntoActiveMap(activeByPlatform, incoming, state.dismissedIds);
      if (nextBatch?.id === incoming.id && incoming.revision >= nextBatch.revision) {
        nextBatch = incoming;
      }
    }
    const active = derivePrimaryActive(activeByPlatform, state.activatedBatchId, state.platform);
    return { activeByPlatform, active, batch: nextBatch };
  }),
  resumeBatch: (batch) => set((state) => {
    const platform = normalizePelicanPlatform(batch.platform);
    const candidates = [state.activeByPlatform[platform], state.active, state.batch, state.startSnapshots.get(batch.id)];
    const latest = candidates.reduce<CodexPelicanBatch>((result, candidate) =>
      candidate?.id === batch.id && candidate.revision > result.revision ? candidate : result, batch);
    const dismissedIds = new Set(state.dismissedIds);
    dismissedIds.delete(batch.id);
    const activeByPlatform: ActiveBatchMap = { ...state.activeByPlatform, [platform]: latest };
    return {
      activeByPlatform,
      active: latest,
      activatedBatchId: batch.id,
      batch: latest,
      platform,
      dismissedIds,
      visible: true,
      view: 'results',
    };
  }),
  start: async (request) => {
    if (get().starting) return;
    const platform = normalizePelicanPlatform(request.platform);
    set({ starting: true, startingPlatform: platform, startSnapshots: new Map() });
    try {
      const batch = await service.startPelican(request);
      get().resumeBatch(batch);
    } finally { set({ starting: false, startingPlatform: null, startSnapshots: new Map() }); }
  },
  showBatch: (batch) => set((state) => {
    const platform = normalizePelicanPlatform(batch.platform);
    const existing = state.activeByPlatform[platform];
    const latest = [existing, state.active, state.batch].reduce<CodexPelicanBatch>((result, candidate) =>
      candidate?.id === batch.id && candidate.revision > result.revision ? candidate : result, batch);
    const isKnownActive = existing?.id === latest.id;
    return {
      view: 'results',
      visible: true,
      platform,
      batch: latest,
      ...(isKnownActive ? { active: latest, activatedBatchId: latest.id } : {}),
    };
  }),
  removeBatch: (batchId) => set((state) => {
    const activeByPlatform = removeFromActiveMap(state.activeByPlatform, batchId);
    const nextActivatedId = state.activatedBatchId === batchId ? null : state.activatedBatchId;
    const active = derivePrimaryActive(activeByPlatform, nextActivatedId, state.platform);
    return {
      dismissedIds: new Set([...state.dismissedIds, batchId]),
      activeByPlatform,
      active,
      activatedBatchId: active?.id ?? null,
      batch: state.batch?.id === batchId ? null : state.batch,
    };
  }),
  clearActiveBatches: () => set({
    activeByPlatform: {},
    active: null,
    activatedBatchId: null,
    batch: null,
  }),
  dismiss: async (batchId) => {
    await service.dismissPelican(batchId);
    set((state) => {
      const activeByPlatform = removeFromActiveMap(state.activeByPlatform, batchId);
      const nextActivatedId = state.activatedBatchId === batchId ? null : state.activatedBatchId;
      const active = derivePrimaryActive(activeByPlatform, nextActivatedId, state.platform);
      return {
        dismissedIds: new Set([...state.dismissedIds, batchId]),
        activeByPlatform,
        active,
        activatedBatchId: active?.id ?? null,
        batch: state.batch?.id === batchId ? null : state.batch,
        visible: false,
      };
    });
  },
}));
