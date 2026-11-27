import { useState, useEffect, useMemo, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { listen } from '@tauri-apps/api/event';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  Check,
  CircleAlert,
  Database,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  Info,
  KeyRound,
  Layers,
  RefreshCw,
  ShieldCheck,
  UserPlus,
} from 'lucide-react';
import * as kiroService from '../services/kiroService';
import type {
  KiroBatchImportItemFailure,
  KiroBatchImportProgressEvent,
  KiroLocalOidcCredentials,
  KiroOidcLoginType,
  KiroSocialProvider,
} from '../services/kiroService';
import {
  KIRO_AWS_REGIONS,
  KIRO_KNOWN_REGION_SET,
  maskKiroSecret,
  parseKiroOidcBatchInput,
  parseKiroSsoTokenBatchInput,
} from '../utils/kiroOidcParser';

const KIRO_SSO_PORTAL_URL = 'https://view.awsapps.com/start';
const KIRO_OIDC_BATCH_JSON_EXAMPLE = `[
  {
    "refreshToken": "aorAAAA...",
    "clientId": "xxxx",
    "clientSecret": "eyJ...",
    "region": "us-east-1",
    "provider": "BuilderId"
  }
]`;
const KIRO_OIDC_BATCH_KAMI_EXAMPLE = `user@example.com----password----aorAAAA...----clientId----clientSecret----BuilderId
aorAAAA...----clientId----clientSecret----us-east-1`;

type OidcSubMode = 'single' | 'batch' | 'local';

interface KiroOidcSsoModalSectionProps {
  mode: 'oidc' | 'sso';
  onImported: (count: number, shouldCloseModal: boolean) => Promise<void> | void;
}

export function KiroOidcSsoModalSection({
  mode,
  onImported,
}: KiroOidcSsoModalSectionProps) {
  const { t } = useTranslation();

  // ─── OIDC Credentials state ──────────────────────────────────────────
  const [oidcSubMode, setOidcSubMode] = useState<OidcSubMode>('single');
  const [loginType, setLoginType] = useState<KiroOidcLoginType>('builderId');
  const [socialProvider, setSocialProvider] = useState<KiroSocialProvider>('Google');
  const [refreshToken, setRefreshToken] = useState('');
  const [clientId, setClientId] = useState('');
  const [clientSecret, setClientSecret] = useState('');
  const [showClientSecret, setShowClientSecret] = useState(false);
  const [startUrl, setStartUrl] = useState('');
  const [clientIdHash, setClientIdHash] = useState<string | undefined>(undefined);
  const [region, setRegion] = useState('us-east-1');
  const [useCustomRegion, setUseCustomRegion] = useState(false);
  const [customRegion, setCustomRegion] = useState('');
  const [oidcBatchInput, setOidcBatchInput] = useState('');

  // Local OIDC credential reader state
  const [localCreds, setLocalCreds] = useState<KiroLocalOidcCredentials | null>(null);
  const [localLoading, setLocalLoading] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);

  // ─── SSO Token state ─────────────────────────────────────────────────
  const [ssoTokenInput, setSsoTokenInput] = useState('');
  const [ssoRegion, setSsoRegion] = useState('us-east-1');
  const [useCustomSsoRegion, setUseCustomSsoRegion] = useState(false);
  const [customSsoRegion, setCustomSsoRegion] = useState('');

  // ─── Shared submission & feedback state ──────────────────────────────
  const [submitting, setSubmitting] = useState(false);
  const [progress, setProgress] = useState<KiroBatchImportProgressEvent | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [statusSuccess, setStatusSuccess] = useState<string | null>(null);
  const [failures, setFailures] = useState<KiroBatchImportItemFailure[]>([]);

  const effectiveOidcRegion = useMemo(
    () => (useCustomRegion ? customRegion.trim() : region).trim() || 'us-east-1',
    [useCustomRegion, customRegion, region],
  );

  const effectiveSsoRegion = useMemo(
    () => (useCustomSsoRegion ? customSsoRegion.trim() : ssoRegion).trim() || 'us-east-1',
    [useCustomSsoRegion, customSsoRegion, ssoRegion],
  );

  const parsedOidcBatch = useMemo(
    () =>
      parseKiroOidcBatchInput(oidcBatchInput, {
        loginType,
        socialProvider,
        region: effectiveOidcRegion,
      }),
    [oidcBatchInput, loginType, socialProvider, effectiveOidcRegion],
  );

  const parsedSsoTokens = useMemo(
    () => parseKiroSsoTokenBatchInput(ssoTokenInput),
    [ssoTokenInput],
  );

  // Reset transient feedback when switching top mode
  useEffect(() => {
    setStatusError(null);
    setStatusSuccess(null);
    setFailures([]);
    setProgress(null);
  }, [mode]);

  // Subscribe to backend batch progress events
  useEffect(() => {
    const eventName =
      mode === 'oidc' ? 'kiro:oidc-import-progress' : 'kiro:sso-import-progress';
    let unlisten: (() => void) | undefined;
    let disposed = false;

    void listen<KiroBatchImportProgressEvent>(eventName, (event) => {
      if (!disposed) {
        setProgress(event.payload);
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [mode]);

  const applyRegionValue = useCallback((nextRegion: string) => {
    const trimmed = nextRegion.trim() || 'us-east-1';
    if (KIRO_KNOWN_REGION_SET.has(trimmed)) {
      setUseCustomRegion(false);
      setRegion(trimmed);
      setCustomRegion('');
    } else {
      setUseCustomRegion(true);
      setCustomRegion(trimmed);
    }
  }, []);

  const populateSingleFormFromLocal = useCallback(
    (creds: KiroLocalOidcCredentials) => {
      setLoginType(creds.loginType);
      if (creds.socialProvider) {
        setSocialProvider(creds.socialProvider);
      }
      setRefreshToken(creds.refreshToken);
      setClientId(creds.clientId);
      setClientSecret(creds.clientSecret);
      setStartUrl(creds.startUrl || '');
      setClientIdHash(creds.clientIdHash);
      applyRegionValue(creds.region);
    },
    [applyRegionValue],
  );

  const handleScanLocalOidc = useCallback(async () => {
    setLocalLoading(true);
    setLocalError(null);
    setStatusError(null);
    setStatusSuccess(null);
    try {
      const creds = await kiroService.readLocalKiroOidcCredentials();
      setLocalCreds(creds);
      return creds;
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      setLocalCreds(null);
      setLocalError(msg);
      return null;
    } finally {
      setLocalLoading(false);
    }
  }, []);

  // Auto-scan local cache when opening the "Local Import" sub-mode inside OIDC tab
  useEffect(() => {
    if (mode === 'oidc' && oidcSubMode === 'local' && !localCreds && !localLoading && !localError) {
      void handleScanLocalOidc();
    }
  }, [mode, oidcSubMode, localCreds, localLoading, localError, handleScanLocalOidc]);

  const handleQuickFillFromLocal = async () => {
    const creds = await handleScanLocalOidc();
    if (!creds) {
      return;
    }
    populateSingleFormFromLocal(creds);
    setStatusSuccess(
      t('kiro.oidc.localFilled', '已从本机 Kiro 缓存自动填充凭证，请核对后点击验证添加'),
    );
  };

  const handleSingleOidcSubmit = async () => {
    const rt = refreshToken.trim();
    if (!rt) {
      setStatusError(t('kiro.oidc.refreshTokenRequired', '请填写 Refresh Token'));
      return;
    }
    if (loginType !== 'social') {
      if (!clientId.trim()) {
        setStatusError(t('kiro.oidc.clientIdRequired', '请填写 Client ID'));
        return;
      }
      if (!clientSecret.trim()) {
        setStatusError(t('kiro.oidc.clientSecretRequired', '请填写 Client Secret'));
        return;
      }
    }

    setSubmitting(true);
    setStatusError(null);
    setStatusSuccess(null);
    setFailures([]);
    try {
      const account = await kiroService.addKiroAccountWithOidc({
        refreshToken: rt,
        clientId: loginType === 'social' ? undefined : clientId.trim(),
        clientSecret: loginType === 'social' ? undefined : clientSecret.trim(),
        region: effectiveOidcRegion,
        loginType,
        socialProvider: loginType === 'social' ? socialProvider : undefined,
        startUrl: loginType === 'enterprise' && startUrl.trim() ? startUrl.trim() : undefined,
        clientIdHash,
      });
      setStatusSuccess(
        t('kiro.oidc.addSuccess', '已添加账号：{{email}}', {
          email: account.email || account.id,
        }),
      );
      await onImported(1, true);
    } catch (error) {
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      setSubmitting(false);
    }
  };

  const handleLocalOidcDirectImport = async () => {
    const creds = localCreds ?? (await handleScanLocalOidc());
    if (!creds) return;

    setSubmitting(true);
    setStatusError(null);
    setStatusSuccess(null);
    setFailures([]);
    try {
      const account = await kiroService.addKiroAccountWithOidc({
        refreshToken: creds.refreshToken,
        clientId: creds.loginType === 'social' ? undefined : creds.clientId,
        clientSecret: creds.loginType === 'social' ? undefined : creds.clientSecret,
        region: creds.region,
        loginType: creds.loginType,
        socialProvider: creds.socialProvider,
        startUrl: creds.startUrl,
        clientIdHash: creds.clientIdHash,
      });
      setStatusSuccess(
        t('kiro.oidc.addSuccess', '已添加账号：{{email}}', {
          email: account.email || account.id,
        }),
      );
      await onImported(1, true);
    } catch (error) {
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      setSubmitting(false);
    }
  };

  const handleBatchOidcSubmit = async () => {
    if (parsedOidcBatch.length === 0) {
      setStatusError(
        t(
          'kiro.oidc.batchEmpty',
          '未解析到有效凭证，请粘贴 JSON 数组或每行一条的卡密格式',
        ),
      );
      return;
    }

    setSubmitting(true);
    setStatusError(null);
    setStatusSuccess(null);
    setFailures([]);
    setProgress({
      current: 0,
      total: parsedOidcBatch.length,
      label: '',
      success: 0,
      failed: 0,
    });

    try {
      const result = await kiroService.batchAddKiroAccountsWithOidc(
        parsedOidcBatch.map((entry) => entry.input),
      );
      const importedCount = result.imported.length;
      const failedCount = result.failed.length;
      setFailures(result.failed);

      if (importedCount > 0) {
        await onImported(importedCount, failedCount === 0);
      }

      if (failedCount === 0) {
        setOidcBatchInput('');
        setStatusSuccess(
          t('kiro.oidc.batchAllSuccess', '成功导入 {{count}} 个账号', {
            count: importedCount,
          }),
        );
      } else {
        // Keep only failed items so user can inspect and retry
        const failedLines = result.failed
          .map((item) => parsedOidcBatch[item.index]?.rawSource)
          .filter((item): item is string => Boolean(item));
        if (failedLines.length > 0) {
          setOidcBatchInput(failedLines.join('\n'));
        }
        if (importedCount > 0) {
          setStatusError(
            t(
              'kiro.oidc.batchPartial',
              '成功导入 {{success}} 个，失败 {{failed}} 个（已保留失败项以便重试）',
              { success: importedCount, failed: failedCount },
            ),
          );
        } else {
          setStatusError(
            t('kiro.oidc.batchAllFailed', '全部导入失败（共 {{failed}} 条）', {
              failed: failedCount,
            }),
          );
        }
      }
    } catch (error) {
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      setSubmitting(false);
      setProgress(null);
    }
  };

  const handleSsoSubmit = async () => {
    if (parsedSsoTokens.length === 0) {
      setStatusError(t('kiro.sso.tokenRequired', '请输入至少一个 x-amz-sso_authn Token'));
      return;
    }

    setSubmitting(true);
    setStatusError(null);
    setStatusSuccess(null);
    setFailures([]);

    try {
      if (parsedSsoTokens.length === 1) {
        const account = await kiroService.addKiroAccountWithSsoToken(
          parsedSsoTokens[0],
          effectiveSsoRegion,
        );
        setSsoTokenInput('');
        setStatusSuccess(
          t('kiro.sso.addSuccess', 'SSO 登录成功：{{email}}', {
            email: account.email || account.id,
          }),
        );
        await onImported(1, true);
        return;
      }

      setProgress({
        current: 0,
        total: parsedSsoTokens.length,
        label: '',
        success: 0,
        failed: 0,
      });

      const result = await kiroService.batchAddKiroAccountsWithSsoTokens(
        parsedSsoTokens,
        effectiveSsoRegion,
      );
      const importedCount = result.imported.length;
      const failedCount = result.failed.length;
      setFailures(result.failed);

      if (importedCount > 0) {
        await onImported(importedCount, failedCount === 0);
      }

      if (failedCount === 0) {
        setSsoTokenInput('');
        setStatusSuccess(
          t('kiro.sso.batchAllSuccess', '成功通过 SSO Token 导入 {{count}} 个账号', {
            count: importedCount,
          }),
        );
      } else {
        const failedTokens = result.failed
          .map((item) => parsedSsoTokens[item.index])
          .filter((item): item is string => Boolean(item));
        if (failedTokens.length > 0) {
          setSsoTokenInput(failedTokens.join('\n'));
        }
        if (importedCount > 0) {
          setStatusError(
            t(
              'kiro.sso.batchPartial',
              '成功导入 {{success}} 个，失败 {{failed}} 个（已保留失败 Token）',
              { success: importedCount, failed: failedCount },
            ),
          );
        } else {
          setStatusError(
            t('kiro.sso.batchAllFailed', '全部 SSO Token 导入失败（共 {{failed}} 条）', {
              failed: failedCount,
            }),
          );
        }
      }
    } catch (error) {
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      setSubmitting(false);
      setProgress(null);
    }
  };

  const renderRegionSelector = (
    currentRegion: string,
    isCustom: boolean,
    currentCustom: string,
    onSelectRegion: (value: string) => void,
    onToggleCustom: (custom: boolean) => void,
    onChangeCustom: (value: string) => void,
  ) => (
    <div className="kiro-field-group">
      <label className="kiro-field-label">{t('kiro.oidc.region', 'AWS Region')}</label>
      <div className="kiro-region-row">
        <select
          className="kiro-select"
          value={isCustom ? '__custom__' : currentRegion}
          disabled={submitting}
          onChange={(e) => {
            if (e.target.value === '__custom__') {
              onToggleCustom(true);
            } else {
              onToggleCustom(false);
              onSelectRegion(e.target.value);
            }
          }}
        >
          {KIRO_AWS_REGIONS.map((item) => (
            <option key={item.value} value={item.value}>
              {item.label}
            </option>
          ))}
          <option value="__custom__">
            {t('kiro.oidc.customRegion', '自定义 Region...')}
          </option>
        </select>
        {isCustom && (
          <input
            type="text"
            className="kiro-input mono"
            value={currentCustom}
            disabled={submitting}
            onChange={(e) => onChangeCustom(e.target.value)}
            placeholder="us-east-1"
          />
        )}
      </div>
    </div>
  );

  const renderLoginTypeSelector = (labelText: string) => (
    <div className="kiro-field-group">
      <label className="kiro-field-label">{labelText}</label>
      <div className="kiro-pill-group three-cols">
        <button
          type="button"
          className={`kiro-pill-btn ${loginType === 'builderId' ? 'active' : ''}`}
          disabled={submitting}
          onClick={() => {
            setLoginType('builderId');
            setStatusError(null);
          }}
        >
          {t('kiro.oidc.loginType.builderId', 'Builder ID')}
        </button>
        <button
          type="button"
          className={`kiro-pill-btn ${loginType === 'enterprise' ? 'active' : ''}`}
          disabled={submitting}
          onClick={() => {
            setLoginType('enterprise');
            setStatusError(null);
          }}
        >
          {t('kiro.oidc.loginType.enterprise', 'Enterprise')}
        </button>
        <button
          type="button"
          className={`kiro-pill-btn ${loginType === 'social' ? 'active' : ''}`}
          disabled={submitting}
          onClick={() => {
            setLoginType('social');
            setStatusError(null);
          }}
        >
          {t('kiro.oidc.loginType.social', 'Social')}
        </button>
      </div>

      {loginType === 'social' && (
        <div className="kiro-social-sub-box">
          <div className="kiro-pill-group two-cols compact">
            <button
              type="button"
              className={`kiro-pill-btn ${socialProvider === 'Google' ? 'active' : ''}`}
              disabled={submitting}
              onClick={() => setSocialProvider('Google')}
            >
              Google
            </button>
            <button
              type="button"
              className={`kiro-pill-btn ${socialProvider === 'Github' ? 'active' : ''}`}
              disabled={submitting}
              onClick={() => setSocialProvider('Github')}
            >
              GitHub
            </button>
          </div>
          <p className="kiro-field-hint">
            {t('kiro.oidc.socialHint', 'Social 登录无需填写 Client ID 和 Client Secret，仅需 Refresh Token。')}
          </p>
        </div>
      )}

      {loginType === 'enterprise' && (
        <p className="kiro-field-hint">
          {t(
            'kiro.oidc.enterpriseHint',
            'Enterprise (AWS IAM Identity Center SSO)，Start URL 可选，留空时将自动从 Client Secret 推断。',
          )}
        </p>
      )}
    </div>
  );

  const renderFeedbackBlock = () => (
    <>
      {progress && (
        <div className="add-status loading">
          <RefreshCw size={16} className="loading-spinner" />
          <span>
            {t('kiro.oidc.batchProgress', '正在验证并导入 {{current}} / {{total}}（成功 {{success}}，失败 {{failed}}）...', {
              current: progress.current,
              total: progress.total,
              success: progress.success,
              failed: progress.failed,
            })}
          </span>
        </div>
      )}
      {statusSuccess && (
        <div className="add-status success">
          <Check size={16} />
          <span>{statusSuccess}</span>
        </div>
      )}
      {statusError && (
        <div className="add-status error">
          <CircleAlert size={16} />
          <span>{statusError}</span>
        </div>
      )}
      {failures.length > 0 && (
        <div className="kiro-failure-list">
          {failures.map((item) => (
            <div key={`${item.index}-${item.label}`} className="kiro-failure-item">
              <span className="kiro-failure-label">{item.label}</span>
              <span className="kiro-failure-error">{item.error}</span>
            </div>
          ))}
        </div>
      )}
    </>
  );

  if (mode === 'oidc') {
    return (
      <div className="add-section kiro-oidc-section">
        <p className="section-desc">
          {t(
            'kiro.oidc.desc',
            '手动输入 OIDC 凭证信息添加 Kiro 账号，支持 Builder ID、Enterprise、Social 三种登录类型。',
          )}
        </p>

        {/* Sub-mode switcher: Single / Batch / Local Import */}
        <div className="kiro-submode-bar">
          <button
            type="button"
            className={`kiro-submode-btn ${oidcSubMode === 'single' ? 'active' : ''}`}
            disabled={submitting}
            onClick={() => {
              setOidcSubMode('single');
              setStatusError(null);
              setStatusSuccess(null);
              setFailures([]);
            }}
          >
            <UserPlus size={14} />
            {t('kiro.oidc.mode.single', '单个添加')}
          </button>
          <button
            type="button"
            className={`kiro-submode-btn ${oidcSubMode === 'batch' ? 'active' : ''}`}
            disabled={submitting}
            onClick={() => {
              setOidcSubMode('batch');
              setStatusError(null);
              setStatusSuccess(null);
              setFailures([]);
            }}
          >
            <Layers size={14} />
            {t('kiro.oidc.mode.batch', '批量添加')}
          </button>
          <button
            type="button"
            className={`kiro-submode-btn ${oidcSubMode === 'local' ? 'active' : ''}`}
            disabled={submitting}
            onClick={() => {
              setOidcSubMode('local');
              setStatusError(null);
              setStatusSuccess(null);
              setFailures([]);
            }}
          >
            <Database size={14} />
            {t('kiro.oidc.mode.local', '本地导入')}
          </button>
        </div>

        {/* 1. Single OIDC credential add */}
        {oidcSubMode === 'single' && (
          <div className="kiro-oidc-form">
            {renderLoginTypeSelector(t('kiro.oidc.loginType.label', '登录类型'))}

            <div className="kiro-field-group">
              <div className="kiro-field-label-row">
                <label className="kiro-field-label">
                  {t('kiro.oidc.refreshToken', 'Refresh Token')}
                  <span className="kiro-required">*</span>
                </label>
                <button
                  type="button"
                  className="btn btn-sm btn-outline kiro-inline-local-btn"
                  disabled={submitting || localLoading}
                  onClick={() => void handleQuickFillFromLocal()}
                >
                  {localLoading ? (
                    <RefreshCw size={12} className="loading-spinner" />
                  ) : (
                    <Download size={12} />
                  )}
                  {t('kiro.oidc.fillFromLocal', '从本机读取填入')}
                </button>
              </div>
              <textarea
                className="kiro-textarea mono"
                rows={3}
                value={refreshToken}
                disabled={submitting}
                onChange={(e) => {
                  setRefreshToken(e.target.value);
                  setStatusError(null);
                }}
                placeholder={t('kiro.oidc.refreshTokenPlaceholder', '粘贴 Refresh Token...')}
              />
            </div>

            {loginType !== 'social' && (
              <div className="kiro-two-col-grid">
                <div className="kiro-field-group">
                  <label className="kiro-field-label">
                    {t('kiro.oidc.clientId', 'Client ID')}
                    <span className="kiro-required">*</span>
                  </label>
                  <input
                    type="text"
                    className="kiro-input mono"
                    value={clientId}
                    disabled={submitting}
                    onChange={(e) => {
                      setClientId(e.target.value);
                      setStatusError(null);
                    }}
                    placeholder={t('kiro.oidc.clientIdPlaceholder', '输入 Client ID')}
                  />
                </div>
                <div className="kiro-field-group">
                  <label className="kiro-field-label">
                    {t('kiro.oidc.clientSecret', 'Client Secret')}
                    <span className="kiro-required">*</span>
                  </label>
                  <div className="kiro-secret-input-wrap">
                    <input
                      type={showClientSecret ? 'text' : 'password'}
                      className="kiro-input mono"
                      value={clientSecret}
                      disabled={submitting}
                      onChange={(e) => {
                        setClientSecret(e.target.value);
                        setStatusError(null);
                      }}
                      placeholder={t('kiro.oidc.clientSecretPlaceholder', '输入 Client Secret')}
                    />
                    <button
                      type="button"
                      className="kiro-secret-eye-btn"
                      onClick={() => setShowClientSecret((prev) => !prev)}
                      aria-label={
                        showClientSecret
                          ? t('common.hide', '隐藏')
                          : t('common.show', '显示')
                      }
                    >
                      {showClientSecret ? <EyeOff size={15} /> : <Eye size={15} />}
                    </button>
                  </div>
                </div>
              </div>
            )}

            {loginType === 'enterprise' && (
              <div className="kiro-field-group">
                <label className="kiro-field-label">
                  {t('kiro.oidc.startUrlOptional', 'IAM Identity Center Start URL（可选）')}
                </label>
                <input
                  type="url"
                  className="kiro-input mono"
                  value={startUrl}
                  disabled={submitting}
                  onChange={(e) => setStartUrl(e.target.value)}
                  placeholder="https://example.awsapps.com/start"
                />
              </div>
            )}

            {renderRegionSelector(
              region,
              useCustomRegion,
              customRegion,
              setRegion,
              setUseCustomRegion,
              setCustomRegion,
            )}

            {localError && (
              <div className="add-status error">
                <CircleAlert size={16} />
                <span>{localError}</span>
              </div>
            )}
            {renderFeedbackBlock()}

            <button
              type="button"
              className="btn btn-primary btn-full"
              disabled={submitting || !refreshToken.trim()}
              onClick={() => void handleSingleOidcSubmit()}
            >
              {submitting ? (
                <RefreshCw size={16} className="loading-spinner" />
              ) : (
                <ShieldCheck size={16} />
              )}
              {submitting
                ? t('kiro.oidc.verifying', '正在验证并刷新凭证...')
                : t('kiro.oidc.verifyAndAdd', '验证并添加账号')}
            </button>
          </div>
        )}

        {/* 2. Batch OIDC credential add */}
        {oidcSubMode === 'batch' && (
          <div className="kiro-oidc-form">
            {renderLoginTypeSelector(t('kiro.oidc.defaultLoginType', '默认登录类型（行内未指定时生效）'))}

            {renderRegionSelector(
              region,
              useCustomRegion,
              customRegion,
              setRegion,
              setUseCustomRegion,
              setCustomRegion,
            )}

            <details className="token-format-collapse">
              <summary className="token-format-collapse-summary">
                {t('kiro.oidc.batchFormatSummary', '支持格式与示例（JSON / 卡密 ---- / 纯 Token）')}
              </summary>
              <div className="token-format">
                <p className="token-format-required">
                  {t(
                    'kiro.oidc.batchFormatHint',
                    '支持 JSON 数组、卡密格式（邮箱----密码----RefreshToken----ClientID----ClientSecret----Provider）、简写（RefreshToken----ClientID----ClientSecret----Region）或 Social 每行一个 RefreshToken。',
                  )}
                </p>
                <div className="token-format-group">
                  <div className="token-format-label">JSON</div>
                  <pre className="token-format-code">{KIRO_OIDC_BATCH_JSON_EXAMPLE}</pre>
                </div>
                <div className="token-format-group">
                  <div className="token-format-label">
                    {t('kiro.oidc.batchLineLabel', '按行分隔（---- / | / Tab）')}
                  </div>
                  <pre className="token-format-code">{KIRO_OIDC_BATCH_KAMI_EXAMPLE}</pre>
                </div>
              </div>
            </details>

            <div className="kiro-field-group">
              <div className="kiro-field-label-row">
                <label className="kiro-field-label">
                  {t('kiro.oidc.batchInputLabel', '批量凭证内容')}
                  <span className="kiro-required">*</span>
                </label>
                {parsedOidcBatch.length > 0 && (
                  <span className="kiro-count-badge">
                    {t('kiro.oidc.detectedCount', '已识别 {{count}} 条凭证', {
                      count: parsedOidcBatch.length,
                    })}
                  </span>
                )}
              </div>
              <textarea
                className="kiro-textarea mono"
                rows={6}
                value={oidcBatchInput}
                disabled={submitting}
                onChange={(e) => {
                  setOidcBatchInput(e.target.value);
                  setStatusError(null);
                  setFailures([]);
                }}
                placeholder={t(
                  'kiro.oidc.batchPlaceholder',
                  '粘贴 JSON 数组，或每行一条凭证（例如：refreshToken----clientId----clientSecret----us-east-1）',
                )}
              />
            </div>

            {renderFeedbackBlock()}

            <button
              type="button"
              className="btn btn-primary btn-full"
              disabled={submitting || parsedOidcBatch.length === 0}
              onClick={() => void handleBatchOidcSubmit()}
            >
              {submitting ? (
                <RefreshCw size={16} className="loading-spinner" />
              ) : (
                <Layers size={16} />
              )}
              {submitting
                ? t('kiro.oidc.batchImporting', '正在批量验证导入...')
                : t('kiro.oidc.batchImportAction', '批量验证并导入 ({{count}})', {
                    count: parsedOidcBatch.length,
                  })}
            </button>
          </div>
        )}

        {/* 3. Local OIDC cache import */}
        {oidcSubMode === 'local' && (
          <div className="kiro-oidc-form">
            <div className="kiro-info-card">
              <Info size={16} className="kiro-info-icon" />
              <div className="kiro-info-body">
                <div className="kiro-info-title">
                  {t('kiro.oidc.localTitle', '从本机 AWS SSO 缓存自动读取 OIDC 凭证')}
                </div>
                <p className="kiro-info-desc">
                  {t(
                    'kiro.oidc.localDesc',
                    '自动读取 ~/.aws/sso/cache/kiro-auth-token.json 及其关联的 <clientIdHash>.json 客户端注册文件。',
                  )}
                </p>
              </div>
            </div>

            {localLoading && (
              <div className="add-status loading">
                <RefreshCw size={16} className="loading-spinner" />
                <span>{t('kiro.oidc.localScanning', '正在读取本机 Kiro OIDC 凭证...')}</span>
              </div>
            )}

            {localError && (
              <div className="add-status error">
                <CircleAlert size={16} />
                <span>{localError}</span>
              </div>
            )}

            {localCreds && (
              <div className="kiro-local-preview-card">
                <div className="kiro-local-preview-row">
                  <span>{t('kiro.oidc.loginType.label', '登录类型')}</span>
                  <strong>
                    {localCreds.loginType === 'enterprise'
                      ? 'Enterprise'
                      : localCreds.loginType === 'social'
                        ? `Social (${localCreds.socialProvider || 'Google'})`
                        : 'Builder ID'}
                  </strong>
                </div>
                <div className="kiro-local-preview-row">
                  <span>{t('kiro.oidc.region', 'AWS Region')}</span>
                  <code>{localCreds.region}</code>
                </div>
                <div className="kiro-local-preview-row">
                  <span>{t('kiro.oidc.refreshToken', 'Refresh Token')}</span>
                  <code>{maskKiroSecret(localCreds.refreshToken)}</code>
                </div>
                {localCreds.loginType !== 'social' && (
                  <>
                    <div className="kiro-local-preview-row">
                      <span>{t('kiro.oidc.clientId', 'Client ID')}</span>
                      <code>{maskKiroSecret(localCreds.clientId)}</code>
                    </div>
                    <div className="kiro-local-preview-row">
                      <span>{t('kiro.oidc.clientSecret', 'Client Secret')}</span>
                      <code>{maskKiroSecret(localCreds.clientSecret)}</code>
                    </div>
                  </>
                )}
                {localCreds.startUrl && (
                  <div className="kiro-local-preview-row">
                    <span>Start URL</span>
                    <code>{localCreds.startUrl}</code>
                  </div>
                )}
              </div>
            )}

            {renderFeedbackBlock()}

            <div className="kiro-local-actions">
              <button
                type="button"
                className="btn btn-outline"
                disabled={submitting || localLoading}
                onClick={() => void handleScanLocalOidc()}
              >
                <RefreshCw size={14} className={localLoading ? 'loading-spinner' : ''} />
                {t('kiro.oidc.localRescan', '重新扫描')}
              </button>
              {localCreds && (
                <button
                  type="button"
                  className="btn btn-secondary"
                  disabled={submitting}
                  onClick={() => {
                    populateSingleFormFromLocal(localCreds);
                    setOidcSubMode('single');
                    setStatusSuccess(
                      t(
                        'kiro.oidc.localFilled',
                        '已从本机 Kiro 缓存自动填充凭证，请核对后点击验证添加',
                      ),
                    );
                  }}
                >
                  {t('kiro.oidc.fillToForm', '填入表单编辑')}
                </button>
              )}
              <button
                type="button"
                className="btn btn-primary"
                disabled={submitting || localLoading || !localCreds}
                onClick={() => void handleLocalOidcDirectImport()}
              >
                {submitting ? (
                  <RefreshCw size={15} className="loading-spinner" />
                ) : (
                  <Database size={15} />
                )}
                {t('kiro.oidc.localDirectImport', '验证并直接导入')}
              </button>
            </div>
          </div>
        )}
      </div>
    );
  }

  // ─── 3. SSO Token mode ───────────────────────────────────────────────
  return (
    <div className="add-section kiro-sso-section">
      <div className="kiro-info-card">
        <Info size={16} className="kiro-info-icon" />
        <div className="kiro-info-body">
          <div className="kiro-info-title-row">
            <span className="kiro-info-title">
              {t('kiro.sso.howToTitle', '如何获取 SSO Token (x-amz-sso_authn)？')}
            </span>
            <button
              type="button"
              className="btn btn-sm btn-outline kiro-open-portal-btn"
              onClick={() => void openUrl(KIRO_SSO_PORTAL_URL)}
            >
              <ExternalLink size={12} />
              {t('kiro.sso.openPortal', '打开 AWS 登录页')}
            </button>
          </div>
          <ol className="kiro-step-list">
            <li>
              {t(
                'kiro.sso.step1',
                '在浏览器中访问 view.awsapps.com/start 并登录 AWS Builder ID 账号',
              )}
            </li>
            <li>
              {t('kiro.sso.step2', '按 F12 打开开发者工具 → Application → Cookies')}
            </li>
            <li>
              {t(
                'kiro.sso.step3',
                '找到并复制 x-amz-sso_authn 的值（支持直接粘贴完整 Cookie 键值或每行一个批量导入）',
              )}
            </li>
          </ol>
        </div>
      </div>

      <div className="kiro-oidc-form">
        <div className="kiro-field-group">
          <div className="kiro-field-label-row">
            <label className="kiro-field-label">
              x-amz-sso_authn
              <span className="kiro-required">*</span>
            </label>
            {parsedSsoTokens.length > 0 && (
              <span className="kiro-count-badge">
                {t('kiro.sso.detectedCount', '已识别 {{count}} 个 Token', {
                  count: parsedSsoTokens.length,
                })}
              </span>
            )}
          </div>
          <textarea
            className="kiro-textarea mono"
            rows={5}
            value={ssoTokenInput}
            disabled={submitting}
            onChange={(e) => {
              setSsoTokenInput(e.target.value);
              setStatusError(null);
              setFailures([]);
            }}
            placeholder={t(
              'kiro.sso.placeholder',
              '粘贴 x-amz-sso_authn 值，支持每行一个批量导入...\neyJlbmMiOiJBMjU2...',
            )}
          />
        </div>

        {renderRegionSelector(
          ssoRegion,
          useCustomSsoRegion,
          customSsoRegion,
          setSsoRegion,
          setUseCustomSsoRegion,
          setCustomSsoRegion,
        )}

        {renderFeedbackBlock()}

        <button
          type="button"
          className="btn btn-primary btn-full"
          disabled={submitting || parsedSsoTokens.length === 0}
          onClick={() => void handleSsoSubmit()}
        >
          {submitting ? (
            <RefreshCw size={16} className="loading-spinner" />
          ) : (
            <KeyRound size={16} />
          )}
          {submitting
            ? t('kiro.sso.importing', '正在通过 SSO Token 授权并获取账号...')
            : parsedSsoTokens.length > 1
              ? t('kiro.sso.batchImportAction', '批量使用 SSO Token 导入 ({{count}})', {
                  count: parsedSsoTokens.length,
                })
              : t('kiro.sso.importAction', '使用 SSO Token 添加账号')}
        </button>
      </div>
    </div>
  );
}
