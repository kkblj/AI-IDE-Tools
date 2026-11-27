import { useEffect, useState } from 'react';
import { CLI_PLATFORM_IDS, type CliAccountState, type CliPlatformId } from '../types/cliAccounts';
import { listAccounts } from '../services/cliAccountService';

export function useCliAccountsOverview() {
  const [states, setStates] = useState<Partial<Record<CliPlatformId, CliAccountState>>>({});
  useEffect(() => {
    let active = true;
    let generation = 0;
    const refresh = async () => {
      const current = ++generation;
      const results = await Promise.allSettled(CLI_PLATFORM_IDS.map(listAccounts));
      if (!active || current !== generation) return;
      setStates((previous) => {
        const next = { ...previous };
        results.forEach((result, index) => { if (result.status === 'fulfilled') next[CLI_PLATFORM_IDS[index]] = result.value; });
        return next;
      });
    };
    void refresh();
    window.addEventListener('cli-accounts-changed', refresh);
    window.addEventListener('focus', refresh);
    return () => { active = false; window.removeEventListener('cli-accounts-changed', refresh); window.removeEventListener('focus', refresh); };
  }, []);
  return states;
}
