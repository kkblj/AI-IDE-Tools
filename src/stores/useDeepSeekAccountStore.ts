import {
  getDeepSeekAccountDisplayEmail,
  getDeepSeekPlanBadge,
  getDeepSeekUsage,
  type DeepSeekAccount,
} from '../types/deepseek';
import * as deepseekService from '../services/deepseekService';
import { getProviderCurrentAccountId } from '../services/providerCurrentAccountService';
import { createProviderAccountStore } from './createProviderAccountStore';

const CACHE_KEY = 'agtools.deepseek.accounts.cache';
const CURRENT_ID_KEY = 'agtools.deepseek.current_account_id';

export const useDeepSeekAccountStore = createProviderAccountStore<DeepSeekAccount>(
  CACHE_KEY,
  {
    listAccounts: deepseekService.listDeepSeekAccounts,
    deleteAccount: deepseekService.deleteDeepSeekAccount,
    deleteAccounts: deepseekService.deleteDeepSeekAccounts,
    injectAccount: deepseekService.switchDeepSeekAccount,
    refreshToken: deepseekService.refreshDeepSeekAccount,
    refreshAllTokens: deepseekService.refreshAllDeepSeekAccounts,
    importFromJson: deepseekService.importDeepSeekFromJson,
    exportAccounts: deepseekService.exportDeepSeekAccounts,
    updateAccountTags: deepseekService.updateDeepSeekAccountTags,
  },
  {
    getDisplayEmail: getDeepSeekAccountDisplayEmail,
    getPlanBadge: getDeepSeekPlanBadge,
    getUsage: getDeepSeekUsage,
  },
  {
    platformId: 'deepseek',
    currentAccountIdKey: CURRENT_ID_KEY,
    resolveCurrentAccountId: () => getProviderCurrentAccountId('deepseek'),
  },
);
