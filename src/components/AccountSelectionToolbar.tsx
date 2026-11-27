import { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { BarChart3, FolderPlus, LogOut, Play } from 'lucide-react';
import { PlatformGroupTabs } from './PlatformGroupTabs';
import { AccountGroupModal, AddToGroupModal } from './AccountGroupModal';
import type { UsePlatformAccountGroupsReturn } from '../hooks/usePlatformAccountGroups';
import { useCodexPelicanStore } from '../stores/useCodexPelicanStore';
import { useUnifiedUsageStore } from '../stores/useUnifiedUsageStore';
import type { PelicanPlatform } from '../types/codexPelican';

export interface AccountSelectionToolbarProps {
  selectedCount: number;
  allSelected: boolean;
  disabled?: boolean;
  onToggleSelectAll: () => void;
  onClearSelection: () => void;
  actions?: ReactNode;
  children?: ReactNode;

  /** 通用平台分组 Hook 返回对象，传入后自动在中间渲染分组 Tabs，并在操作栏追加加入/移出分组按钮及自动挂载弹窗 */
  grouping?: UsePlatformAccountGroupsReturn;
  /** 用于分组 Tabs 统计各组账号数量及分组内添加账号 */
  accounts?: Array<{ id: string; [key: string]: any }>;
  /** 当前选中的账号 ID 列表，用于加入/移出分组 */
  selectedIds?: string[];
  /** 平台标识，传入后常驻显示与 Codex 一致的「账号测智」入口 */
  pelicanPlatform?: PelicanPlatform;
}

export function AccountSelectionToolbar({
  selectedCount,
  allSelected,
  disabled = false,
  onToggleSelectAll,
  onClearSelection,
  actions,
  children,
  grouping,
  accounts,
  selectedIds,
  pelicanPlatform,
}: AccountSelectionToolbarProps) {
  const { t } = useTranslation();
  const hasSelection = selectedCount > 0;

  const middleContent = children ?? (grouping ? (
    <PlatformGroupTabs
      groups={grouping.groups}
      activeGroupId={grouping.activeGroupId}
      onSelectGroup={grouping.setActiveGroupId}
      onOpenManage={() => grouping.setShowManageModal(true)}
      accounts={accounts || []}
    />
  ) : null);

  const resolvedActions = (
    <>
      {grouping && (
        <>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            onClick={() => grouping.setShowAddToGroupModal(true)}
            title={t('accounts.groups.addToGroup', '加入分组')}
            aria-label={t('accounts.groups.addToGroup', '加入分组')}
          >
            <FolderPlus size={14} />
          </button>
          {grouping.activeGroup && (
            <button
              type="button"
              className="btn btn-secondary icon-only"
              onClick={() => void grouping.handleRemoveFromGroup(selectedIds || [])}
              title={t('accounts.groups.removeFromGroup', '从分组移出')}
              aria-label={t('accounts.groups.removeFromGroup', '从分组移出')}
            >
              <LogOut size={14} />
            </button>
          )}
        </>
      )}
      {actions}
    </>
  );

  return (
    <>
      <div className={`codex-overview-selection-bar account-selection-toolbar ${middleContent ? 'has-middle' : ''}`}>
        <div className="codex-overview-selection-left">
          <label className="codex-overview-select-all">
            <input
              type="checkbox"
              checked={allSelected}
              disabled={disabled}
              onChange={onToggleSelectAll}
            />
            <span>{t('common.selectAll', '全选')}</span>
          </label>
          {hasSelection && (
            <>
              <span className="codex-overview-selected-count">
                {t('claude.selection.selected', '已选 {{count}}', { count: selectedCount })}
              </span>
              <button
                type="button"
                className="codex-overview-clear-selection-btn"
                onClick={onClearSelection}
              >
                {t('messages.clearSelection', '取消选择')}
              </button>
            </>
          )}
        </div>
        {middleContent && (
          <div className="account-selection-toolbar-middle">
            {middleContent}
          </div>
        )}
        {(hasSelection || pelicanPlatform) && (
          <div className="codex-overview-selection-actions">
            {pelicanPlatform && (
              <>
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() =>
                    useUnifiedUsageStore
                      .getState()
                      .openForScope(
                        pelicanPlatform,
                        selectedIds && selectedIds.length === 1 ? selectedIds[0] : null,
                      )
                  }
                >
                  <BarChart3 size={14} />
                  <span>{t('nav.usageStats', '用量统计')}</span>
                </button>
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => useCodexPelicanStore.getState().openForPlatform(pelicanPlatform, selectedIds ?? [])}
                >
                  <Play size={14} />
                  <span>{t('pelican.title')}</span>
                </button>
              </>
            )}
            {hasSelection && resolvedActions}
          </div>
        )}
      </div>

      {grouping && (
        <>
          <AccountGroupModal
            isOpen={grouping.showManageModal}
            onClose={() => grouping.setShowManageModal(false)}
            platform={grouping.platform}
            onGroupsChanged={grouping.reloadGroups}
            accounts={accounts}
          />

          <AddToGroupModal
            isOpen={grouping.showAddToGroupModal}
            onClose={() => grouping.setShowAddToGroupModal(false)}
            accountIds={selectedIds || []}
            platform={grouping.platform}
            onAdded={() => {
              void grouping.reloadGroups();
              onClearSelection();
            }}
          />
        </>
      )}
    </>
  );
}
