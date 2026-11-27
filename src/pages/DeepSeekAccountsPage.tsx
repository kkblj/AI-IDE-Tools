import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronDown,
  CircleAlert,
  Copy,
  Database,
  ExternalLink,
  Eye,
  EyeOff,
  FileUp,
  Globe,
  Info,
  KeyRound,
  LayoutGrid,
  List,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  Sparkles,
  Tag,
  Trash2,
  Upload,
  Wallet,
  X,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
import { readTextFile } from '@tauri-apps/plugin-fs';
import { openUrl } from '@tauri-apps/plugin-opener';
import { PlatformOverviewTabsHeader } from '../components/platform/PlatformOverviewTabsHeader';
import { AccountSelectionToolbar } from '../components/AccountSelectionToolbar';
import { ExportJsonModal } from '../components/ExportJsonModal';
import { ModalErrorMessage, useModalErrorState } from '../components/ModalErrorMessage';
import { PaginationControls } from '../components/PaginationControls';
import { TagEditModal } from '../components/TagEditModal';
import { AccountLastUsed } from '../components/AccountLastUsed';
import { DeepSeekIcon } from '../components/icons/DeepSeekIcon';
import { useDeepSeekAccountStore } from '../stores/useDeepSeekAccountStore';
import * as deepseekService from '../services/deepseekService';
import {
  extractDeepSeekTokensFromInput,
  formatDeepSeekWalletsSummary,
  getDeepSeekAccountDisplayEmail,
  getDeepSeekAccountSubtitle,
  getDeepSeekPlanBadge,
  getDeepSeekPrimaryBalanceAmount,
  getDeepSeekStatusTone,
  isDeepSeekApiKeyAccount,
  type DeepSeekAccount,
} from '../types/deepseek';
import { usePlatformAccountGroups } from '../hooks/usePlatformAccountGroups';
import { assignAccountsToPlatformGroup } from '../services/platformGroupService';
import { useExportJsonModal } from '../hooks/useExportJsonModal';
import { useEscClose } from '../hooks/useEscClose';
import { usePagination, buildPaginationPageSizeStorageKey, isEveryIdSelected } from '../hooks/usePagination';
import { compareCurrentAccountFirst } from '../utils/currentAccountSort';
import {
  isPrivacyModeEnabledByDefault,
  maskSensitiveValue,
  persistPrivacyModeEnabled,
  PRIVACY_MODE_CHANGED_EVENT,
} from '../utils/privacy';
import './DeepSeekAccountsPage.css';

type DeepSeekAddTab = 'oauth' | 'token' | 'import';
type DeepSeekTokenMode = 'auto' | 'api_key' | 'oauth';
type DeepSeekFilterMode = 'all' | 'oauth' | 'api_key' | 'available' | 'abnormal';
type DeepSeekSortKey = 'created_at' | 'balance';

const FLOW_NOTICE_COLLAPSED_KEY = 'agtools.deepseek.flow_notice_collapsed';
const VIEW_MODE_KEY = 'agtools.deepseek.view_mode';

function readBoolSetting(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key);
    if (raw === '1' || raw === 'true') return true;
    if (raw === '0' || raw === 'false') return false;
  } catch {
    // ignore storage failures
  }
  return fallback;
}

function formatShortTime(ts?: number | null): string {
  if (!ts) return '--';
  const d = new Date(ts * 1000);
  if (Number.isNaN(d.getTime())) return '--';
  return d.toLocaleString(undefined, {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function DeepSeekAccountsPage() {
  const { t } = useTranslation();
  const {
    accounts,
    currentAccountId,
    loading,
    fetchAccounts,
    fetchCurrentAccountId,
    deleteAccounts,
    refreshToken,
    updateAccountTags,
  } = useDeepSeekAccountStore();

  const grouping = usePlatformAccountGroups('deepseek');

  const [viewMode, setViewMode] = useState<'grid' | 'list'>(() => {
    try {
      return localStorage.getItem(VIEW_MODE_KEY) === 'list' ? 'list' : 'grid';
    } catch {
      return 'grid';
    }
  });
  const [flowNoticeCollapsed, setFlowNoticeCollapsed] = useState<boolean>(() =>
    readBoolSetting(FLOW_NOTICE_COLLAPSED_KEY, false),
  );
  const [privacyMode, setPrivacyMode] = useState<boolean>(isPrivacyModeEnabledByDefault);
  const [searchQuery, setSearchQuery] = useState('');
  const [filterMode, setFilterMode] = useState<DeepSeekFilterMode>('all');
  const [selectedTag, setSelectedTag] = useState<string>('');
  const [sortBy, setSortBy] = useState<DeepSeekSortKey>('created_at');
  const [sortDirection, setSortDirection] = useState<'desc' | 'asc'>('desc');
  const [selected, setSelected] = useState<Set<string>>(new Set());

  const [refreshingIds, setRefreshingIds] = useState<Set<string>>(new Set());
  const [refreshingAll, setRefreshingAll] = useState(false);
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [bannerMessage, setBannerMessage] = useState<{ text: string; tone?: 'error' } | null>(null);

  // Add account modal state
  const [showAddModal, setShowAddModal] = useState(false);
  const [addTab, setAddTab] = useState<DeepSeekAddTab>('oauth');
  const [addStatus, setAddStatus] = useState<'idle' | 'loading' | 'success' | 'error'>('idle');
  const [addMessage, setAddMessage] = useState('');

  // OAuth browser login state
  const [oauthSession, setOauthSession] = useState<deepseekService.DeepSeekOAuthStartResponse | null>(null);
  const [oauthWaiting, setOauthWaiting] = useState(false);
  const [oauthUrlCopied, setOauthUrlCopied] = useState(false);
  const [oauthManualInput, setOauthManualInput] = useState('');
  const [oauthManualSubmitting, setOauthManualSubmitting] = useState(false);
  const oauthSessionRef = useRef<deepseekService.DeepSeekOAuthStartResponse | null>(null);
  oauthSessionRef.current = oauthSession;

  // Token / API key login state
  const [tokenMode, setTokenMode] = useState<DeepSeekTokenMode>('auto');
  const [tokenLabel, setTokenLabel] = useState('');
  const [tokenBaseUrl, setTokenBaseUrl] = useState('');
  const [tokenNote, setTokenNote] = useState('');
  const [tokenInput, setTokenInput] = useState('');
  const [tokenFailures, setTokenFailures] = useState<deepseekService.DeepSeekBatchImportFailure[]>([]);

  // JSON paste state
  const [jsonInput, setJsonInput] = useState('');

  // Delete & Tag modals
  const [deleteConfirm, setDeleteConfirm] = useState<{ ids: string[]; message: string } | null>(null);
  const [deleting, setDeleting] = useState(false);
  const deleteError = useModalErrorState();
  const [tagModalAccount, setTagModalAccount] = useState<DeepSeekAccount | null>(null);

  const exportModal = useExportJsonModal({
    exportFilePrefix: 'deepseek_accounts',
    exportJsonByIds: deepseekService.exportDeepSeekAccounts,
    onError: (err) => {
      setBannerMessage({ text: t('messages.exportFailed', { error: String(err) }), tone: 'error' });
    },
  });

  useEffect(() => {
    void fetchAccounts();
    void fetchCurrentAccountId();
  }, [fetchAccounts, fetchCurrentAccountId]);

  useEffect(() => {
    const onPrivacy = (event: Event) => {
      const next = (event as CustomEvent<boolean>).detail;
      if (typeof next === 'boolean') setPrivacyMode(next);
    };
    window.addEventListener(PRIVACY_MODE_CHANGED_EVENT, onPrivacy as EventListener);
    return () => window.removeEventListener(PRIVACY_MODE_CHANGED_EVENT, onPrivacy as EventListener);
  }, []);

  useEffect(() => {
    return () => {
      const active = oauthSessionRef.current;
      if (active) {
        void deepseekService.cancelDeepSeekOAuthLogin(active.loginId).catch(() => {});
      }
    };
  }, []);

  const maskText = useCallback(
    (value: string) => (privacyMode ? maskSensitiveValue(value, true) : value),
    [privacyMode],
  );

  const togglePrivacy = () => {
    const next = !privacyMode;
    setPrivacyMode(next);
    persistPrivacyModeEnabled(next);
  };

  const toggleViewMode = (next: 'grid' | 'list') => {
    setViewMode(next);
    try {
      localStorage.setItem(VIEW_MODE_KEY, next);
    } catch {
      // ignore
    }
  };

  const toggleFlowNotice = () => {
    setFlowNoticeCollapsed((prev) => {
      const next = !prev;
      try {
        localStorage.setItem(FLOW_NOTICE_COLLAPSED_KEY, next ? '1' : '0');
      } catch {
        // ignore
      }
      return next;
    });
  };

  const availableTags = useMemo(() => {
    const set = new Set<string>();
    accounts.forEach((acc) => (acc.tags ?? []).forEach((tag) => set.add(tag)));
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  }, [accounts]);

  const activeGroupMemberSet = useMemo(() => {
    if (!grouping.activeGroup) return null;
    return new Set(grouping.activeGroup.accountIds);
  }, [grouping.activeGroup]);

  const filteredAccounts = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const list = accounts.filter((acc) => {
      if (activeGroupMemberSet && !activeGroupMemberSet.has(acc.id)) return false;
      if (filterMode === 'oauth' && isDeepSeekApiKeyAccount(acc)) return false;
      if (filterMode === 'api_key' && !isDeepSeekApiKeyAccount(acc)) return false;
      if (filterMode === 'available' && getDeepSeekStatusTone(acc) !== 'normal') return false;
      if (filterMode === 'abnormal' && getDeepSeekStatusTone(acc) === 'normal') return false;
      if (selectedTag && !(acc.tags ?? []).includes(selectedTag)) return false;
      if (q) {
        const hay = [
          getDeepSeekAccountDisplayEmail(acc),
          acc.email,
          acc.contact,
          acc.nickname,
          acc.note,
          acc.api_base_url,
          ...(acc.tags ?? []),
        ]
          .filter(Boolean)
          .join(' ')
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    return [...list].sort((a, b) => {
      const curDiff = compareCurrentAccountFirst(a.id, b.id, currentAccountId);
      if (curDiff !== 0) return curDiff;
      const diff =
        sortBy === 'balance'
          ? getDeepSeekPrimaryBalanceAmount(b) - getDeepSeekPrimaryBalanceAmount(a)
          : b.created_at - a.created_at;
      return sortDirection === 'desc' ? diff : -diff;
    });
  }, [
    accounts,
    activeGroupMemberSet,
    currentAccountId,
    filterMode,
    searchQuery,
    selectedTag,
    sortBy,
    sortDirection,
  ]);

  const pagination = usePagination({
    items: filteredAccounts,
    storageKey: buildPaginationPageSizeStorageKey('DeepSeek'),
  });
  const paginatedIds = useMemo(() => pagination.pageItems.map((a) => a.id), [pagination.pageItems]);
  const allPaginatedSelected = isEveryIdSelected(selected, paginatedIds);

  const detectedTokens = useMemo(() => extractDeepSeekTokensFromInput(tokenInput), [tokenInput]);

  const resetAddState = useCallback(() => {
    setAddStatus('idle');
    setAddMessage('');
    setOauthManualInput('');
    setOauthManualSubmitting(false);
    setOauthUrlCopied(false);
    setTokenInput('');
    setTokenLabel('');
    setTokenBaseUrl('');
    setTokenNote('');
    setTokenFailures([]);
    setJsonInput('');
  }, []);

  const closeAddModal = useCallback(() => {
    const active = oauthSessionRef.current;
    if (active) {
      void deepseekService.cancelDeepSeekOAuthLogin(active.loginId).catch(() => {});
      setOauthSession(null);
      setOauthWaiting(false);
    }
    setShowAddModal(false);
    resetAddState();
  }, [resetAddState]);

  const openAddModal = useCallback(
    (tab: DeepSeekAddTab = 'oauth') => {
      setAddTab(tab);
      setTokenMode('auto');
      resetAddState();
      setShowAddModal(true);
    },
    [resetAddState],
  );

  useEscClose(showAddModal, closeAddModal);
  useEscClose(Boolean(deleteConfirm) && !deleting, () => {
    setDeleteConfirm(null);
    deleteError.clear();
  });

  const assignToActiveGroup = useCallback(
    async (imported: DeepSeekAccount[]) => {
      if (!grouping.activeGroupId || imported.length === 0) return;
      try {
        await assignAccountsToPlatformGroup(
          'deepseek',
          grouping.activeGroupId,
          imported.map((a) => a.id),
        );
        await grouping.reloadGroups();
      } catch {
        // best effort
      }
    },
    [grouping],
  );

  // ---- OAuth browser login ----
  const handleStartOAuth = async () => {
    setAddStatus('loading');
    setAddMessage(t('deepseek.oauth.starting', '正在发起 DeepSeek 官方 OAuth 授权...'));
    setOauthWaiting(true);
    try {
      const started = await deepseekService.startDeepSeekOAuthLogin();
      setOauthSession(started);
      setAddMessage(t('deepseek.oauth.waiting', '请在浏览器中完成 DeepSeek 登录，授权后将自动同步账号...'));
      void openUrl(started.authUrl).catch(() => {});

      const account = await deepseekService.completeDeepSeekOAuthLogin(started.loginId);
      setOauthSession(null);
      setOauthWaiting(false);
      await fetchAccounts();
      await fetchCurrentAccountId();
      await assignToActiveGroup([account]);
      setAddStatus('success');
      setAddMessage(
        t('deepseek.oauth.success', {
          email: maskText(getDeepSeekAccountDisplayEmail(account)),
          defaultValue: '已成功添加 DeepSeek 账号：{{email}}',
        }),
      );
      window.setTimeout(() => {
        setShowAddModal(false);
        resetAddState();
      }, 1200);
    } catch (err) {
      setOauthSession(null);
      setOauthWaiting(false);
      const errText = String(err).replace(/^Error:\s*/, '');
      if (errText.includes('已取消')) {
        setAddStatus('idle');
        setAddMessage('');
      } else {
        setAddStatus('error');
        setAddMessage(errText);
      }
    }
  };

  const handleCancelOAuth = async () => {
    const active = oauthSessionRef.current;
    if (active) {
      await deepseekService.cancelDeepSeekOAuthLogin(active.loginId).catch(() => {});
    }
    setOauthSession(null);
    setOauthWaiting(false);
    setAddStatus('idle');
    setAddMessage('');
  };

  const handleCopyOAuthUrl = async () => {
    if (!oauthSession?.authUrl) return;
    try {
      await navigator.clipboard.writeText(oauthSession.authUrl);
      setOauthUrlCopied(true);
      window.setTimeout(() => setOauthUrlCopied(false), 1200);
    } catch {
      // ignore
    }
  };

  const handleSubmitManualCallback = async () => {
    const active = oauthSessionRef.current;
    const raw = oauthManualInput.trim();
    if (!active || !raw) return;
    setOauthManualSubmitting(true);
    try {
      await deepseekService.submitDeepSeekOAuthCallback(active.loginId, raw);
      setOauthManualInput('');
    } catch (err) {
      setAddStatus('error');
      setAddMessage(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setOauthManualSubmitting(false);
    }
  };

  // ---- API Key / Token login (single or batch) ----
  const handleTokenLogin = async () => {
    if (detectedTokens.length === 0) {
      setAddStatus('error');
      setAddMessage(t('deepseek.token.invalid', '请输入有效的 DeepSeek API Key (sk-...) 或 OAuth 令牌'));
      return;
    }

    let unlisten: UnlistenFn | undefined;
    setTokenFailures([]);
    setAddStatus('loading');
    setAddMessage(
      t('deepseek.token.importing', {
        current: 1,
        total: detectedTokens.length,
        defaultValue: '正在校验并添加 DeepSeek 账号 {{current}}/{{total}}...',
      }),
    );

    try {
      unlisten = await listen<{ current?: number; total?: number; email?: string }>(
        'deepseek:token-import-progress',
        (event) => {
          const current = Number(event.payload?.current ?? 0);
          const total = Number(event.payload?.total ?? detectedTokens.length);
          const email = event.payload?.email?.trim();
          if (current > 0 && total > 0) {
            const base = t('deepseek.token.importing', {
              current,
              total,
              defaultValue: '正在校验并添加 DeepSeek 账号 {{current}}/{{total}}...',
            });
            setAddMessage(email ? `${base} (${maskText(email)})` : base);
          }
        },
      );

      // Parse optional per-line "label----token" labels when multiple lines are pasted
      const lineLabels = new Map<string, string>();
      for (const line of tokenInput.split(/\r?\n/)) {
        const clean = line.trim();
        if (!clean || !clean.includes('----')) continue;
        const [lhs, rhs] = clean.split('----');
        if (lhs?.trim() && rhs?.trim()) {
          lineLabels.set(rhs.trim(), lhs.trim());
        }
      }

      const entries: deepseekService.DeepSeekTokenImportEntry[] = detectedTokens.map((tok, idx) => ({
        token: tok,
        authMode: tokenMode,
        label:
          lineLabels.get(tok) ||
          (tokenLabel.trim()
            ? detectedTokens.length > 1
              ? `${tokenLabel.trim()} #${idx + 1}`
              : tokenLabel.trim()
            : null),
        apiBaseUrl: tokenBaseUrl.trim() || null,
        note: tokenNote.trim() || null,
      }));

      const result = await deepseekService.batchAddDeepSeekAccountsWithTokens(entries);
      setTokenFailures(result.failed);

      if (result.imported.length > 0) {
        await fetchAccounts();
        await fetchCurrentAccountId();
        await assignToActiveGroup(result.imported);
      }

      if (result.failed.length === 0 && result.imported.length > 0) {
        setAddStatus('success');
        setAddMessage(
          t('deepseek.token.success', {
            count: result.imported.length,
            defaultValue: '已成功添加 {{count}} 个 DeepSeek 账号',
          }),
        );
        window.setTimeout(() => {
          setShowAddModal(false);
          resetAddState();
        }, 1200);
      } else if (result.imported.length > 0) {
        setAddStatus('success');
        setAddMessage(
          t('deepseek.token.partial', {
            success: result.imported.length,
            fail: result.failed.length,
            defaultValue: '导入完成：成功 {{success}} 个，失败 {{fail}} 个',
          }),
        );
      } else {
        setAddStatus('error');
        setAddMessage(result.failed[0]?.error || t('deepseek.token.failed', '添加失败，请检查令牌是否有效'));
      }
    } catch (err) {
      setAddStatus('error');
      setAddMessage(String(err).replace(/^Error:\s*/, ''));
    } finally {
      if (unlisten) unlisten();
    }
  };

  // ---- Local & JSON import ----
  const handleImportLocal = async () => {
    setAddStatus('loading');
    setAddMessage(t('deepseek.import.importingLocal', '正在读取本机 DeepSeek Harness 登录凭据...'));
    try {
      const imported = await deepseekService.importDeepSeekFromLocal();
      await fetchAccounts();
      await fetchCurrentAccountId();
      await assignToActiveGroup(imported);
      setAddStatus('success');
      setAddMessage(
        t('deepseek.import.localSuccess', {
          count: imported.length,
          defaultValue: '已从本机 DeepSeek Harness 导入 {{count}} 个账号',
        }),
      );
      window.setTimeout(() => {
        setShowAddModal(false);
        resetAddState();
      }, 1200);
    } catch (err) {
      setAddStatus('error');
      setAddMessage(String(err).replace(/^Error:\s*/, ''));
    }
  };

  const handleImportJsonContent = async (rawJson: string) => {
    const trimmed = rawJson.trim();
    if (!trimmed) {
      setAddStatus('error');
      setAddMessage(t('deepseek.import.emptyJson', '请粘贴账号 JSON 内容'));
      return;
    }
    setAddStatus('loading');
    setAddMessage(t('deepseek.import.importingJson', '正在导入 DeepSeek JSON 账号...'));
    try {
      const imported = await deepseekService.importDeepSeekFromJson(trimmed);
      await fetchAccounts();
      await fetchCurrentAccountId();
      await assignToActiveGroup(imported);
      setAddStatus('success');
      setAddMessage(t('messages.importSuccess', { count: imported.length }));
      window.setTimeout(() => {
        setShowAddModal(false);
        resetAddState();
      }, 1200);
    } catch (err) {
      setAddStatus('error');
      setAddMessage(String(err).replace(/^Error:\s*/, ''));
    }
  };

  const handleImportJsonFile = async () => {
    try {
      const picked = await openFileDialog({
        multiple: false,
        filters: [{ name: 'JSON', extensions: ['json'] }],
      });
      if (!picked || Array.isArray(picked)) return;
      const content = await readTextFile(picked);
      await handleImportJsonContent(content);
    } catch (err) {
      setAddStatus('error');
      setAddMessage(String(err).replace(/^Error:\s*/, ''));
    }
  };

  // ---- Account actions ----
  const handleSwitch = async (account: DeepSeekAccount) => {
    setSwitchingId(account.id);
    setBannerMessage(null);
    try {
      const msg = await deepseekService.switchDeepSeekAccount(account.id);
      await fetchAccounts();
      await fetchCurrentAccountId();
      setBannerMessage({ text: msg });
    } catch (err) {
      setBannerMessage({
        text: t('messages.switchFailed', { error: String(err).replace(/^Error:\s*/, '') }),
        tone: 'error',
      });
    } finally {
      setSwitchingId(null);
    }
  };

  const handleRefreshOne = async (accountId: string) => {
    setRefreshingIds((prev) => new Set(prev).add(accountId));
    try {
      await refreshToken(accountId);
    } catch (err) {
      setBannerMessage({
        text: String(err).replace(/^Error:\s*/, ''),
        tone: 'error',
      });
    } finally {
      setRefreshingIds((prev) => {
        const next = new Set(prev);
        next.delete(accountId);
        return next;
      });
    }
  };

  const handleRefreshAll = async () => {
    if (refreshingAll) return;
    setRefreshingAll(true);
    setBannerMessage(null);
    try {
      const count = await deepseekService.refreshAllDeepSeekAccounts();
      await fetchAccounts();
      setBannerMessage({
        text: t('deepseek.refreshAllSuccess', {
          count,
          defaultValue: '已刷新 {{count}} 个 DeepSeek 账号余额与状态',
        }),
      });
    } catch (err) {
      setBannerMessage({ text: String(err).replace(/^Error:\s*/, ''), tone: 'error' });
    } finally {
      setRefreshingAll(false);
    }
  };

  const handleCopyCredential = async (account: DeepSeekAccount) => {
    try {
      await navigator.clipboard.writeText(account.access_token);
      setCopiedId(account.id);
      window.setTimeout(() => setCopiedId((prev) => (prev === account.id ? null : prev)), 1400);
    } catch {
      // ignore
    }
  };

  const requestDelete = (ids: string[]) => {
    if (ids.length === 0) return;
    deleteError.clear();
    setDeleteConfirm({
      ids,
      message:
        ids.length === 1
          ? t('messages.deleteConfirm')
          : t('messages.batchDeleteConfirm', { count: ids.length }),
    });
  };

  const confirmDelete = async () => {
    if (!deleteConfirm || deleting) return;
    setDeleting(true);
    deleteError.clear();
    try {
      await deleteAccounts(deleteConfirm.ids);
      setSelected((prev) => {
        const next = new Set(prev);
        deleteConfirm.ids.forEach((id) => next.delete(id));
        return next;
      });
      setDeleteConfirm(null);
    } catch (err) {
      deleteError.set(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setDeleting(false);
    }
  };

  const handleExport = async () => {
    const visibleSet = new Set(filteredAccounts.map((a) => a.id));
    const picked = Array.from(selected).filter((id) => visibleSet.has(id));
    const ids = picked.length > 0 ? picked : filteredAccounts.map((a) => a.id);
    if (ids.length === 0) return;
    await exportModal.startExport(ids);
  };

  const toggleSelect = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (paginatedIds.length === 0) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (allPaginatedSelected) {
        paginatedIds.forEach((id) => next.delete(id));
      } else {
        paginatedIds.forEach((id) => next.add(id));
      }
      return next;
    });
  };

  const renderStatusBadge = (account: DeepSeekAccount) => {
    const tone = getDeepSeekStatusTone(account);
    const status = String(account.status || '').toLowerCase();
    let label = t('deepseek.status.normal', '可用');
    if (status === 'expired') label = t('deepseek.status.expired', '已过期');
    else if (status === 'insufficient' || account.is_available === false) {
      label = t('deepseek.status.insufficient', '余额不足');
    } else if (status === 'error') {
      label = t('deepseek.status.error', '刷新异常');
    }
    return <span className={`deepseek-status-pill ${tone}`}>{label}</span>;
  };

  return (
    <div className="main-content ghcp-accounts-page deepseek-accounts-page">
      <PlatformOverviewTabsHeader platform="deepseek" active="overview" tabs={['overview']} />

      {/* Collapsible flow notice */}
      <div className={`deepseek-flow-notice ${flowNoticeCollapsed ? 'collapsed' : ''}`}>
        <button type="button" className="deepseek-flow-notice-header" onClick={toggleFlowNotice}>
          <span className="deepseek-flow-notice-title">
            <Info size={14} />
            {t('deepseek.flowNotice.title', 'DeepSeek 多账号管理说明（点击展开/收起）')}
          </span>
          <ChevronDown size={14} className={flowNoticeCollapsed ? '' : 'rotated'} />
        </button>
        {!flowNoticeCollapsed && (
          <div className="deepseek-flow-notice-body">
            <p>
              {t(
                'deepseek.flowNotice.desc',
                '支持同时管理多个 DeepSeek 官方 OAuth 账号（与 DeepSeek Harness Web/Desktop 共享 ~/.dsh/.credentials.yaml 无缝切换）与多个 DeepSeek API Key (sk-...) 账号，实时查看充值余额与赠金余额。',
              )}
            </p>
            <div className="deepseek-flow-notice-endpoints">
              <span>OpenAI Base URL: <code>https://api.deepseek.com</code></span>
              <span>Anthropic Base URL: <code>https://api.deepseek.com/anthropic</code></span>
            </div>
          </div>
        )}
      </div>

      {bannerMessage && (
        <div className={`deepseek-banner ${bannerMessage.tone === 'error' ? 'error' : 'info'}`}>
          <span>{bannerMessage.text}</span>
          <button type="button" onClick={() => setBannerMessage(null)} aria-label={t('common.close')}>
            <X size={14} />
          </button>
        </div>
      )}

      {/* Toolbar */}
      <div className="toolbar">
        <div className="toolbar-left">
          <div className="search-box">
            <Search size={16} className="search-icon" />
            <input
              type="text"
              placeholder={t('deepseek.search', '搜索 DeepSeek 账号、备注或标签...')}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
          </div>

          <div className="view-switcher">
            <button
              type="button"
              className={`view-btn ${viewMode === 'list' ? 'active' : ''}`}
              onClick={() => toggleViewMode('list')}
              title={t('accounts.view.list', '列表视图')}
            >
              <List size={16} />
            </button>
            <button
              type="button"
              className={`view-btn ${viewMode === 'grid' ? 'active' : ''}`}
              onClick={() => toggleViewMode('grid')}
              title={t('accounts.view.grid', '卡片视图')}
            >
              <LayoutGrid size={16} />
            </button>
          </div>

          <select
            className="deepseek-filter-select"
            value={filterMode}
            onChange={(e) => setFilterMode(e.target.value as DeepSeekFilterMode)}
            aria-label={t('deepseek.filter.label', '筛选类型')}
          >
            <option value="all">{t('deepseek.filter.all', '全部账号')} ({accounts.length})</option>
            <option value="oauth">{t('deepseek.filter.oauth', 'OAuth 账号')}</option>
            <option value="api_key">{t('deepseek.filter.apiKey', 'API Key 账号')}</option>
            <option value="available">{t('deepseek.filter.available', '余额可用')}</option>
            <option value="abnormal">{t('deepseek.filter.abnormal', '余额不足 / 异常')}</option>
          </select>

          {availableTags.length > 0 && (
            <select
              className="deepseek-filter-select"
              value={selectedTag}
              onChange={(e) => setSelectedTag(e.target.value)}
              aria-label={t('accounts.filterTags', '标签筛选')}
            >
              <option value="">{t('deepseek.filter.allTags', '全部标签')}</option>
              {availableTags.map((tag) => (
                <option key={tag} value={tag}>
                  {tag}
                </option>
              ))}
            </select>
          )}

          <select
            className="deepseek-filter-select"
            value={sortBy}
            onChange={(e) => setSortBy(e.target.value as DeepSeekSortKey)}
            aria-label={t('deepseek.sort.label', '排序')}
          >
            <option value="created_at">{t('deepseek.sort.createdAt', '按创建时间')}</option>
            <option value="balance">{t('deepseek.sort.balance', '按账户余额')}</option>
          </select>

          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={() => setSortDirection((prev) => (prev === 'desc' ? 'asc' : 'desc'))}
            title={
              sortDirection === 'desc'
                ? t('accounts.sort.descTooltip', '当前：降序，点击切换为升序')
                : t('accounts.sort.ascTooltip', '当前：升序，点击切换为降序')
            }
          >
            {sortDirection === 'desc' ? <ArrowDown size={15} /> : <ArrowUp size={15} />}
          </button>
        </div>

        <div className="toolbar-right">
          <button
            type="button"
            className="btn btn-primary icon-only"
            onClick={() => openAddModal('oauth')}
            title={t('deepseek.addAccount', '添加 DeepSeek 账号')}
          >
            <Plus size={16} />
          </button>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={handleRefreshAll}
            disabled={refreshingAll || accounts.length === 0}
            title={t('accounts.refreshAll', '刷新全部')}
          >
            <RefreshCw size={15} className={refreshingAll ? 'loading-spinner' : ''} />
          </button>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={togglePrivacy}
            title={privacyMode ? t('privacy.showSensitive', '显示敏感信息') : t('privacy.hideSensitive', '隐藏敏感信息')}
          >
            {privacyMode ? <EyeOff size={15} /> : <Eye size={15} />}
          </button>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={() => openAddModal('import')}
            title={t('accounts.tabs.import', '导入')}
          >
            <Database size={15} />
          </button>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={handleExport}
            disabled={accounts.length === 0 || exportModal.preparing}
            title={t('accounts.export', '导出')}
          >
            <Upload size={15} />
          </button>
        </div>
      </div>

      {/* Selection + Grouping + Pelican + Usage Toolbar */}
      <AccountSelectionToolbar
        selectedCount={selected.size}
        allSelected={allPaginatedSelected}
        disabled={paginatedIds.length === 0}
        onToggleSelectAll={toggleSelectAll}
        onClearSelection={() => setSelected(new Set())}
        grouping={grouping}
        accounts={accounts}
        selectedIds={Array.from(selected)}
        pelicanPlatform="deepseek"
        actions={
          selected.size > 0 ? (
            <button
              type="button"
              className="btn btn-danger icon-only"
              onClick={() => requestDelete(Array.from(selected))}
              title={t('common.delete', '删除')}
            >
              <Trash2 size={14} />
            </button>
          ) : null
        }
      />

      {/* Empty / Loading / Content */}
      {loading && accounts.length === 0 ? (
        <div className="deepseek-empty-state">
          <RefreshCw size={24} className="loading-spinner" />
          <p>{t('common.loading', '加载中...')}</p>
        </div>
      ) : filteredAccounts.length === 0 ? (
        <div className="deepseek-empty-state">
          <DeepSeekIcon size={40} />
          <h3>{t('deepseek.noAccounts', '暂无 DeepSeek 账号')}</h3>
          <p>
            {t(
              'deepseek.noAccountsHint',
              '支持通过浏览器 OAuth 登录多个官方 DeepSeek 账号，或批量导入 DeepSeek API Key (sk-...)。',
            )}
          </p>
          <div className="deepseek-empty-actions">
            <button type="button" className="btn btn-primary" onClick={() => openAddModal('oauth')}>
              <Globe size={15} /> {t('deepseek.tabs.oauth', '浏览器 OAuth 登录')}
            </button>
            <button type="button" className="btn btn-secondary" onClick={() => openAddModal('token')}>
              <KeyRound size={15} /> {t('deepseek.tabs.token', 'API Key / 令牌登录')}
            </button>
            <button type="button" className="btn btn-secondary" onClick={() => openAddModal('import')}>
              <Sparkles size={15} /> {t('deepseek.import.fromLocal', '从本机 DSH 导入')}
            </button>
          </div>
        </div>
      ) : viewMode === 'grid' ? (
        <div className="deepseek-cards-grid">
          {pagination.pageItems.map((account) => {
            const isCurrent = currentAccountId === account.id;
            const isSelected = selected.has(account.id);
            const isRefreshing = refreshingIds.has(account.id);
            const isSwitching = switchingId === account.id;
            const displayName = maskText(getDeepSeekAccountDisplayEmail(account));
            const subtitle = getDeepSeekAccountSubtitle(account);
            const walletText = formatDeepSeekWalletsSummary(account.wallets);
            const bonusText = formatDeepSeekWalletsSummary(account.bonus_wallets);
            const toppedText = formatDeepSeekWalletsSummary(account.topped_up_wallets);
            const isApiKey = isDeepSeekApiKeyAccount(account);

            return (
              <div
                key={account.id}
                className={`deepseek-account-card ${isCurrent ? 'current' : ''} ${isSelected ? 'selected' : ''}`}
              >
                <div className="deepseek-card-header">
                  <label className="deepseek-card-check">
                    <input
                      type="checkbox"
                      checked={isSelected}
                      onChange={() => toggleSelect(account.id)}
                    />
                  </label>
                  <div className="deepseek-card-identity">
                    <div className="deepseek-card-title-row">
                      <span className="deepseek-card-name" title={displayName}>
                        {displayName}
                      </span>
                      {isCurrent && (
                        <span className="deepseek-current-pill">
                          {t('accounts.status.current', '当前')}
                        </span>
                      )}
                      <span className={`deepseek-mode-pill ${isApiKey ? 'api-key' : 'oauth'}`}>
                        {getDeepSeekPlanBadge(account)}
                      </span>
                      {renderStatusBadge(account)}
                    </div>
                    {subtitle && (
                      <div className="deepseek-card-subtitle" title={maskText(subtitle)}>
                        {maskText(subtitle)}
                      </div>
                    )}
                  </div>
                </div>

                {/* Balance / Wallet breakdown */}
                <div className="deepseek-wallet-box">
                  <div className="deepseek-wallet-row main">
                    <span className="deepseek-wallet-label">
                      <Wallet size={13} />
                      {isApiKey
                        ? t('deepseek.balance.total', '总余额')
                        : t('deepseek.balance.wallet', '充值余额')}
                    </span>
                    <span className="deepseek-wallet-value">{walletText || '—'}</span>
                  </div>
                  {bonusText && (
                    <div className="deepseek-wallet-row sub">
                      <span className="deepseek-wallet-label">
                        {t('deepseek.balance.bonus', '赠金余额')}
                      </span>
                      <span className="deepseek-wallet-value bonus">{bonusText}</span>
                    </div>
                  )}
                  {isApiKey && toppedText && (
                    <div className="deepseek-wallet-row sub">
                      <span className="deepseek-wallet-label">
                        {t('deepseek.balance.toppedUp', '充值本金')}
                      </span>
                      <span className="deepseek-wallet-value">{toppedText}</span>
                    </div>
                  )}
                  {account.quota_query_last_error && (
                    <div className="deepseek-wallet-error" title={account.quota_query_last_error}>
                      <CircleAlert size={12} />
                      <span>{account.quota_query_last_error}</span>
                    </div>
                  )}
                </div>

                {/* Models & Note & Tags */}
                {(account.models && account.models.length > 0) && (
                  <div className="deepseek-models-row">
                    {account.models.slice(0, 4).map((m) => (
                      <span key={m} className="deepseek-model-chip">
                        {m}
                      </span>
                    ))}
                    {account.models.length > 4 && (
                      <span className="deepseek-model-chip muted">+{account.models.length - 4}</span>
                    )}
                  </div>
                )}

                {account.note && (
                  <div className="deepseek-card-note" title={account.note}>
                    {account.note}
                  </div>
                )}

                {account.tags && account.tags.length > 0 && (
                  <div className="deepseek-tags-row">
                    {account.tags.map((tag) => (
                      <span key={tag} className="deepseek-tag-chip">
                        {tag}
                      </span>
                    ))}
                  </div>
                )}

                <div className="deepseek-card-meta">
                  <AccountLastUsed
                    accountId={account.id}
                    lastSwitchedAt={account.last_switched_at}
                    createdAt={account.created_at}
                    refreshAt={account.usage_updated_at}
                    formatDate={formatShortTime}
                  />
                  <span>
                    {t('deepseek.updatedAt', '更新')}: {formatShortTime(account.usage_updated_at)}
                  </span>
                </div>

                <div className="deepseek-card-actions">
                  <button
                    type="button"
                    className={`btn btn-sm ${isCurrent ? 'btn-secondary' : 'btn-primary'}`}
                    onClick={() => void handleSwitch(account)}
                    disabled={isSwitching}
                    title={
                      isApiKey
                        ? t('deepseek.switchApiKeyHint', '设为当前活跃 API Key 账号')
                        : t('deepseek.switchOAuthHint', '切换并写入 ~/.dsh/.credentials.yaml')
                    }
                  >
                    {isSwitching ? (
                      <RefreshCw size={13} className="loading-spinner" />
                    ) : (
                      <Play size={13} />
                    )}
                    <span>{isCurrent ? t('deepseek.reapply', '重新应用') : t('accounts.actions.switch', '切换账号')}</span>
                  </button>

                  <button
                    type="button"
                    className="btn btn-secondary btn-sm icon-only"
                    onClick={() => void handleRefreshOne(account.id)}
                    disabled={isRefreshing}
                    title={t('deepseek.refreshBalance', '刷新余额')}
                  >
                    <RotateCw size={13} className={isRefreshing ? 'loading-spinner' : ''} />
                  </button>

                  <button
                    type="button"
                    className="btn btn-secondary btn-sm icon-only"
                    onClick={() => void handleCopyCredential(account)}
                    title={
                      isApiKey
                        ? t('deepseek.copyApiKey', '复制 API Key')
                        : t('deepseek.copyToken', '复制 OAuth 令牌')
                    }
                  >
                    {copiedId === account.id ? <Check size={13} /> : <Copy size={13} />}
                  </button>

                  {account.top_up_url && (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm icon-only"
                      onClick={() => void openUrl(account.top_up_url!)}
                      title={t('deepseek.openTopUp', '打开 DeepSeek 充值页')}
                    >
                      <ExternalLink size={13} />
                    </button>
                  )}

                  <button
                    type="button"
                    className="btn btn-secondary btn-sm icon-only"
                    onClick={() => setTagModalAccount(account)}
                    title={t('accounts.editTags', '编辑标签')}
                  >
                    <Tag size={13} />
                  </button>

                  <button
                    type="button"
                    className="btn btn-secondary btn-sm icon-only danger"
                    onClick={() => requestDelete([account.id])}
                    title={t('common.delete', '删除')}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : (
        <div className="deepseek-table-wrap">
          <table className="deepseek-table">
            <thead>
              <tr>
                <th style={{ width: 34 }}>
                  <input
                    type="checkbox"
                    checked={allPaginatedSelected}
                    onChange={toggleSelectAll}
                  />
                </th>
                <th>{t('deepseek.table.account', '账号')}</th>
                <th>{t('deepseek.table.type', '类型')}</th>
                <th>{t('deepseek.table.balance', '余额 / 赠金')}</th>
                <th>{t('deepseek.table.status', '状态')}</th>
                <th>{t('deepseek.table.updated', '更新时间')}</th>
                <th style={{ textAlign: 'right' }}>{t('common.shared.columns.actions', '操作')}</th>
              </tr>
            </thead>
            <tbody>
              {pagination.pageItems.map((account) => {
                const isCurrent = currentAccountId === account.id;
                const isRefreshing = refreshingIds.has(account.id);
                const isSwitching = switchingId === account.id;
                const displayName = maskText(getDeepSeekAccountDisplayEmail(account));
                const walletText = formatDeepSeekWalletsSummary(account.wallets);
                const bonusText = formatDeepSeekWalletsSummary(account.bonus_wallets);
                const isApiKey = isDeepSeekApiKeyAccount(account);
                return (
                  <tr key={account.id} className={isCurrent ? 'current' : ''}>
                    <td>
                      <input
                        type="checkbox"
                        checked={selected.has(account.id)}
                        onChange={() => toggleSelect(account.id)}
                      />
                    </td>
                    <td>
                      <div className="deepseek-table-account">
                        <span className="deepseek-card-name">{displayName}</span>
                        {isCurrent && (
                          <span className="deepseek-current-pill">
                            {t('accounts.status.current', '当前')}
                          </span>
                        )}
                      </div>
                      {account.note && <div className="deepseek-card-subtitle">{account.note}</div>}
                    </td>
                    <td>
                      <span className={`deepseek-mode-pill ${isApiKey ? 'api-key' : 'oauth'}`}>
                        {getDeepSeekPlanBadge(account)}
                      </span>
                    </td>
                    <td>
                      <div className="deepseek-table-balance">
                        <span>{walletText || '—'}</span>
                        {bonusText && (
                          <span className="deepseek-wallet-value bonus">
                            +{bonusText}
                          </span>
                        )}
                      </div>
                    </td>
                    <td>{renderStatusBadge(account)}</td>
                    <td>{formatShortTime(account.usage_updated_at)}</td>
                    <td>
                      <div className="deepseek-table-actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm icon-only"
                          onClick={() => void handleSwitch(account)}
                          disabled={isSwitching}
                          title={t('accounts.actions.switch', '切换账号')}
                        >
                          {isSwitching ? (
                            <RefreshCw size={13} className="loading-spinner" />
                          ) : (
                            <Play size={13} />
                          )}
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm icon-only"
                          onClick={() => void handleRefreshOne(account.id)}
                          disabled={isRefreshing}
                          title={t('deepseek.refreshBalance', '刷新余额')}
                        >
                          <RotateCw size={13} className={isRefreshing ? 'loading-spinner' : ''} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm icon-only"
                          onClick={() => void handleCopyCredential(account)}
                          title={t('common.copy', '复制')}
                        >
                          {copiedId === account.id ? <Check size={13} /> : <Copy size={13} />}
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm icon-only"
                          onClick={() => setTagModalAccount(account)}
                          title={t('accounts.editTags', '编辑标签')}
                        >
                          <Tag size={13} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm icon-only danger"
                          onClick={() => requestDelete([account.id])}
                          title={t('common.delete', '删除')}
                        >
                          <Trash2 size={13} />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      <PaginationControls
        totalItems={pagination.totalItems}
        currentPage={pagination.currentPage}
        totalPages={pagination.totalPages}
        pageSize={pagination.pageSize}
        pageSizeOptions={pagination.pageSizeOptions}
        rangeStart={pagination.rangeStart}
        rangeEnd={pagination.rangeEnd}
        canGoPrevious={pagination.canGoPrevious}
        canGoNext={pagination.canGoNext}
        onPageSizeChange={pagination.setPageSize}
        onPreviousPage={pagination.goToPreviousPage}
        onNextPage={pagination.goToNextPage}
      />

      {/* Add DeepSeek Account Modal */}
      {showAddModal && (
        <div className="modal-overlay" onClick={closeAddModal}>
          <div
            className="modal modal-lg add-account-modal platform-account-add-modal"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-header">
              <h2 className="deepseek-modal-title">
                <DeepSeekIcon size={18} />
                {t('deepseek.addAccount', '添加 DeepSeek 账号')}
              </h2>
              <button type="button" className="modal-close" onClick={closeAddModal}>
                <X size={20} />
              </button>
            </div>
            <div className="modal-body">
              <div className="add-tabs">
                <button
                  type="button"
                  className={`add-tab ${addTab === 'oauth' ? 'active' : ''}`}
                  onClick={() => {
                    if (oauthSession) void handleCancelOAuth();
                    setAddTab('oauth');
                    resetAddState();
                  }}
                >
                  <Globe size={14} /> {t('deepseek.tabs.oauth', '浏览器 OAuth')}
                </button>
                <button
                  type="button"
                  className={`add-tab ${addTab === 'token' ? 'active' : ''}`}
                  onClick={() => {
                    if (oauthSession) void handleCancelOAuth();
                    setAddTab('token');
                    resetAddState();
                  }}
                >
                  <KeyRound size={14} /> {t('deepseek.tabs.token', 'API Key / 令牌')}
                </button>
                <button
                  type="button"
                  className={`add-tab ${addTab === 'import' ? 'active' : ''}`}
                  onClick={() => {
                    if (oauthSession) void handleCancelOAuth();
                    setAddTab('import');
                    resetAddState();
                  }}
                >
                  <Database size={14} /> {t('deepseek.tabs.import', '本机 / JSON 导入')}
                </button>
              </div>

              {addTab === 'oauth' && (
                <div className="add-panel">
                  <div className="oauth-hint">
                    <Globe size={18} />
                    <span>
                      {t(
                        'deepseek.oauth.desc',
                        '通过 DeepSeek 官方平台 (platform.deepseek.com) PKCE OAuth 登录，可重复登录并保存多个 DeepSeek 账号；切换账号时会自动写入 ~/.dsh/.credentials.yaml。',
                      )}
                    </span>
                  </div>

                  <div className="oauth-actions">
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => void handleStartOAuth()}
                      disabled={oauthWaiting}
                    >
                      {oauthWaiting ? (
                        <RefreshCw size={15} className="loading-spinner" />
                      ) : (
                        <Globe size={15} />
                      )}
                      {oauthWaiting
                        ? t('deepseek.oauth.waitingBtn', '等待浏览器授权完成...')
                        : t('deepseek.oauth.startBtn', '打开浏览器授权登录')}
                    </button>
                    {oauthWaiting && (
                      <button
                        type="button"
                        className="btn btn-secondary"
                        onClick={() => void handleCancelOAuth()}
                      >
                        {t('common.cancel', '取消')}
                      </button>
                    )}
                  </div>

                  {oauthSession && (
                    <>
                      <div className="oauth-link">
                        <label>{t('accounts.oauth.linkLabel', '授权链接')}</label>
                        <div className="oauth-link-row">
                          <input type="text" value={oauthSession.authUrl} readOnly />
                          <button
                            type="button"
                            className="btn btn-secondary icon-only"
                            onClick={() => void handleCopyOAuthUrl()}
                            title={t('common.copy', '复制')}
                          >
                            {oauthUrlCopied ? <Check size={14} /> : <Copy size={14} />}
                          </button>
                        </div>
                      </div>

                      <div className="oauth-link">
                        <label>
                          {t(
                            'deepseek.oauth.manualLabel',
                            '手动粘贴回调地址或授权码（仅当自动回调未触发时使用）',
                          )}
                        </label>
                        <div className="oauth-link-row oauth-manual-input">
                          <input
                            type="text"
                            value={oauthManualInput}
                            onChange={(e) => setOauthManualInput(e.target.value)}
                            placeholder="http://127.0.0.1:.../oauth/callback?code=...&state=..."
                          />
                          <button
                            type="button"
                            className="btn btn-secondary"
                            onClick={() => void handleSubmitManualCallback()}
                            disabled={!oauthManualInput.trim() || oauthManualSubmitting}
                          >
                            {oauthManualSubmitting ? (
                              <RefreshCw size={14} className="loading-spinner" />
                            ) : (
                              <Check size={14} />
                            )}{' '}
                            {t('deepseek.oauth.submitCallback', '提交回调')}
                          </button>
                        </div>
                      </div>
                    </>
                  )}
                </div>
              )}

              {addTab === 'token' && (
                <div className="add-panel">
                  <p className="add-panel-desc">
                    {t(
                      'deepseek.token.desc',
                      '输入单个或多个 DeepSeek API Key (sk-...) 或 OAuth 账号令牌 (x-dsh-auth-token)，支持每行一条或「备注名----sk-...」格式批量导入。',
                    )}
                  </p>

                  <div className="antigravity-segmented-group">
                    <span className="antigravity-segmented-label">
                      {t('deepseek.token.modeLabel', '凭据类型')}
                    </span>
                    <div className="antigravity-segmented">
                      <button
                        type="button"
                        className={`antigravity-segmented-btn ${tokenMode === 'auto' ? 'active' : ''}`}
                        onClick={() => setTokenMode('auto')}
                        disabled={addStatus === 'loading'}
                      >
                        <Sparkles size={13} />
                        <span>{t('deepseek.token.modeAuto', '自动识别')}</span>
                      </button>
                      <button
                        type="button"
                        className={`antigravity-segmented-btn ${tokenMode === 'api_key' ? 'active' : ''}`}
                        onClick={() => setTokenMode('api_key')}
                        disabled={addStatus === 'loading'}
                      >
                        <KeyRound size={13} />
                        <span>{t('deepseek.token.modeApiKey', 'API Key (sk-...)')}</span>
                      </button>
                      <button
                        type="button"
                        className={`antigravity-segmented-btn ${tokenMode === 'oauth' ? 'active' : ''}`}
                        onClick={() => setTokenMode('oauth')}
                        disabled={addStatus === 'loading'}
                      >
                        <Globe size={13} />
                        <span>{t('deepseek.token.modeOAuth', 'OAuth 令牌')}</span>
                      </button>
                    </div>
                  </div>

                  <div className="antigravity-rt-meta-row">
                    <div className="antigravity-rt-field">
                      <label>{t('deepseek.token.labelField', '账号名称（可选）')}</label>
                      <input
                        type="text"
                        value={tokenLabel}
                        onChange={(e) => setTokenLabel(e.target.value)}
                        placeholder={t('deepseek.token.labelPlaceholder', '例如：主账号 / 生产 Key')}
                        disabled={addStatus === 'loading'}
                      />
                    </div>
                    <div className="antigravity-rt-field">
                      <label>{t('deepseek.token.baseUrlField', 'API Base URL（可选）')}</label>
                      <input
                        type="text"
                        value={tokenBaseUrl}
                        onChange={(e) => setTokenBaseUrl(e.target.value)}
                        placeholder="https://api.deepseek.com"
                        disabled={addStatus === 'loading' || tokenMode === 'oauth'}
                      />
                    </div>
                  </div>

                  <div className="antigravity-rt-field">
                    <label>{t('deepseek.token.noteField', '备注（可选）')}</label>
                    <input
                      type="text"
                      value={tokenNote}
                      onChange={(e) => setTokenNote(e.target.value)}
                      placeholder={t('deepseek.token.notePlaceholder', '为添加的账号附加备注')}
                      disabled={addStatus === 'loading'}
                    />
                  </div>

                  <div className="antigravity-rt-detected-bar">
                    <span>{t('deepseek.token.inputLabel', 'API Key / 令牌列表')}</span>
                    <span
                      className={`antigravity-rt-detected-pill ${detectedTokens.length === 0 ? 'empty' : ''}`}
                    >
                      {detectedTokens.length > 0
                        ? t('deepseek.token.detectedCount', {
                            count: detectedTokens.length,
                            defaultValue: '已识别 {{count}} 个凭据',
                          })
                        : t('deepseek.token.detectedEmpty', '等待输入')}
                    </span>
                  </div>

                  <textarea
                    className="token-input"
                    rows={5}
                    value={tokenInput}
                    onChange={(e) => {
                      setTokenInput(e.target.value);
                      if (tokenFailures.length > 0) setTokenFailures([]);
                    }}
                    placeholder={t(
                      'deepseek.token.placeholder',
                      '粘贴 sk-... 或 OAuth 令牌（每行一个，也支持 名称----sk-... 或 JSON 数组）',
                    )}
                    disabled={addStatus === 'loading'}
                  />

                  {tokenFailures.length > 0 && (
                    <div className="antigravity-rt-failures">
                      {tokenFailures.map((item, idx) => (
                        <div key={`${item.tokenPreview}-${idx}`} className="antigravity-rt-failure-item">
                          <span className="antigravity-rt-failure-token">{item.tokenPreview}</span>
                          <span className="antigravity-rt-failure-error">{item.error}</span>
                        </div>
                      ))}
                    </div>
                  )}

                  <div className="modal-actions">
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => void handleTokenLogin()}
                      disabled={addStatus === 'loading' || detectedTokens.length === 0}
                    >
                      {addStatus === 'loading' ? (
                        <RefreshCw size={14} className="loading-spinner" />
                      ) : (
                        <KeyRound size={14} />
                      )}{' '}
                      {detectedTokens.length > 1
                        ? t('deepseek.token.batchAddBtn', {
                            count: detectedTokens.length,
                            defaultValue: '批量验证并添加 ({{count}})',
                          })
                        : t('deepseek.token.addBtn', '验证并添加')}
                    </button>
                  </div>
                </div>
              )}

              {addTab === 'import' && (
                <div className="add-panel">
                  <div className="import-options">
                    <button
                      type="button"
                      className="import-option featured"
                      onClick={() => void handleImportLocal()}
                      disabled={addStatus === 'loading'}
                    >
                      <div className="import-option-icon">
                        <Sparkles size={20} />
                      </div>
                      <div className="import-option-content">
                        <div className="import-option-title">
                          {t('deepseek.import.fromLocal', '从本机 DeepSeek Harness 导入')}
                        </div>
                        <div className="import-option-desc">
                          {t(
                            'deepseek.import.fromLocalDesc',
                            '自动读取 ~/.dsh/.credentials.yaml ($DSH_HOME) 中的官方登录账号并同步余额与用户信息',
                          )}
                        </div>
                      </div>
                    </button>

                    <button
                      type="button"
                      className="import-option"
                      onClick={() => void handleImportJsonFile()}
                      disabled={addStatus === 'loading'}
                    >
                      <div className="import-option-icon">
                        <FileUp size={20} />
                      </div>
                      <div className="import-option-content">
                        <div className="import-option-title">
                          {t('modals.import.fromFiles', '从本地文件导入')}
                        </div>
                        <div className="import-option-desc">
                          {t(
                            'deepseek.import.fromFileDesc',
                            '选择导出的 DeepSeek JSON 备份或含 api_key / token 字段的 JSON 文件',
                          )}
                        </div>
                      </div>
                    </button>
                  </div>

                  <div className="import-divider">{t('modals.import.orJson', '或粘贴 JSON')}</div>

                  <textarea
                    className="import-json-input"
                    rows={4}
                    value={jsonInput}
                    onChange={(e) => setJsonInput(e.target.value)}
                    placeholder='[{"email": "DeepSeek Prod", "api_key": "sk-..."}]'
                    disabled={addStatus === 'loading'}
                  />

                  <div className="modal-actions">
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => void handleImportJsonContent(jsonInput)}
                      disabled={addStatus === 'loading' || !jsonInput.trim()}
                    >
                      <Database size={14} /> {t('modals.import.jsonBtn', '从 JSON 导入')}
                    </button>
                  </div>
                </div>
              )}

              {addMessage && <div className={`add-feedback ${addStatus}`}>{addMessage}</div>}
            </div>
          </div>
        </div>
      )}

      {/* Delete confirm modal */}
      {deleteConfirm && (
        <div className="modal-overlay" onClick={() => !deleting && setDeleteConfirm(null)}>
          <div className="modal modal-sm" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>{t('common.delete', '删除')}</h2>
              <button
                type="button"
                className="modal-close"
                onClick={() => !deleting && setDeleteConfirm(null)}
              >
                <X size={18} />
              </button>
            </div>
            <div className="modal-body">
              <p>{deleteConfirm.message}</p>
              <ModalErrorMessage message={deleteError.message} scrollKey={deleteError.scrollKey} />
            </div>
            <div className="modal-footer">
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setDeleteConfirm(null)}
                disabled={deleting}
              >
                {t('common.cancel', '取消')}
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={() => void confirmDelete()}
                disabled={deleting}
              >
                {deleting ? <RefreshCw size={14} className="loading-spinner" /> : null}{' '}
                {t('common.delete', '删除')}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Tag modal */}
      {tagModalAccount && (
        <TagEditModal
          isOpen={true}
          initialTags={tagModalAccount.tags ?? []}
          availableTags={availableTags}
          onClose={() => setTagModalAccount(null)}
          onSave={async (tags) => {
            await updateAccountTags(tagModalAccount.id, tags);
            setTagModalAccount(null);
          }}
        />
      )}

      {/* Export JSON modal */}
      <ExportJsonModal
        isOpen={exportModal.showModal}
        title={`DeepSeek ${t('accounts.export', '导出')} JSON`}
        jsonContent={exportModal.jsonContent}
        hidden={exportModal.hidden}
        copied={exportModal.copied}
        saving={exportModal.saving}
        savedPath={exportModal.savedPath}
        canOpenSavedDirectory={exportModal.canOpenSavedDirectory}
        pathCopied={exportModal.pathCopied}
        onClose={exportModal.closeModal}
        onToggleHidden={exportModal.toggleHidden}
        onCopyJson={exportModal.copyJson}
        onSaveJson={exportModal.saveJson}
        onOpenSavedDirectory={exportModal.openSavedDirectory}
        onCopySavedPath={exportModal.copySavedPath}
      />
    </div>
  );
}
