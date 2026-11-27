import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Bird, Download, FolderOpen, KeyRound, LogIn, Pencil, Play, Plus, RefreshCw, Search, Settings2, Trash2, Upload, X } from 'lucide-react';
import { open, save } from '@tauri-apps/plugin-dialog';
import { readTextFile } from '@tauri-apps/plugin-fs';
import { invoke } from '@tauri-apps/api/core';
import { CLI_PLATFORMS, type CliAccount, type CliAccountState, type CliApiInput, type CliPlatformId } from '../types/cliAccounts';
import * as service from '../services/cliAccountService';
import { renderPlatformIcon } from '../utils/platformMeta';
import './CliAccountsPage.css';
import { useCodexPelicanStore } from '../stores/useCodexPelicanStore';

type Dialog = 'login' | 'api' | 'local' | 'cc-switch' | 'settings' | 'rename' | 'remove' | null;
const EMPTY: CliAccountState = { accounts: [], currentAccountId: null, executable: null, configuredExecutable: '' };

export function CliAccountsPage({ platform }: { platform: CliPlatformId }) {
  const spec = CLI_PLATFORMS[platform];
  const [state, setState] = useState<CliAccountState>(EMPTY);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [query, setQuery] = useState('');
  const [dialog, setDialog] = useState<Dialog>(null);
  const [target, setTarget] = useState<CliAccount | null>(null);
  const [name, setName] = useState('');
  const [path, setPath] = useState('');
  const [workingDir, setWorkingDir] = useState('');
  const [api, setApi] = useState<CliApiInput>({ apiKey: '', baseUrl: '', model: '', protocol: spec.api as CliApiInput['protocol'] });
  const mounted = useRef(true);
  const operation = useRef(false);
  const request = useRef(0);
  const dialogRef = useRef<HTMLDialogElement>(null);

  const reload = useCallback(async () => {
    const generation = ++request.current;
    const next = await service.listAccounts(platform);
    if (mounted.current && generation === request.current) setState(next);
  }, [platform]);

  useEffect(() => {
    mounted.current = true;
    reload().catch((e) => { if (mounted.current) setError(String(e)); }).finally(() => { if (mounted.current) setLoading(false); });
    const focus = () => { if (!operation.current) void reload().catch((e) => { if (mounted.current) setError(String(e)); }); };
    window.addEventListener('focus', focus);
    return () => { mounted.current = false; request.current++; window.removeEventListener('focus', focus); };
  }, [reload]);

  useEffect(() => {
    if (dialog) dialogRef.current?.showModal();
    else dialogRef.current?.close();
  }, [dialog]);

  const run = async (action: () => Promise<void>, changesAccounts = false) => {
    if (operation.current) return;
    operation.current = true;
    setBusy(true); setError(''); setNotice('');
    let actionFailed = false;
    try { await action(); }
    catch (e) { actionFailed = true; if (mounted.current) setError(String(e)); }
    // Imports and login can save accounts before a later step fails.
    try { await reload(); }
    catch (e) { if (!actionFailed && mounted.current) setError(String(e)); }
    finally {
      if (changesAccounts) window.dispatchEvent(new CustomEvent('cli-accounts-changed'));
      operation.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  const show = (next: Dialog, account?: CliAccount) => {
    setError(''); setTarget(account ?? null); setName(account?.name ?? '');
    setPath(next === 'settings' ? state.configuredExecutable : '');
    setApi({ apiKey: '', baseUrl: platform === 'gemini' ? 'https://generativelanguage.googleapis.com' : platform === 'kimi' ? 'https://api.kimi.com/coding/v1' : '', model: '', protocol: spec.api as CliApiInput['protocol'] });
    setDialog(next);
  };
  const close = () => { if (!busy) { setDialog(null); setApi((value) => ({ ...value, apiKey: '' })); } };
  const choose = async (directory: boolean, database = false) => {
    try {
      const value = await open({ directory, multiple: false, ...(database ? { filters: [{ name: 'SQLite', extensions: ['db', 'sqlite'] }] } : {}) });
      if (typeof value === 'string') setPath(value);
    } catch (e) { setError(String(e)); }
  };

  const submit = () => run(async () => {
    if (dialog === 'settings') {
      await service.setExecutable(platform, path); setNotice('客户端路径已保存。');
    } else if (dialog === 'rename' && target) {
      await service.renameAccount(platform, target.id, name); setNotice('账号名称已更新。');
    } else if (dialog === 'remove' && target) {
      await service.deleteAccount(platform, target.id); setNotice('账号已从管理列表移除，本地会话目录已保留。');
    } else if (dialog === 'local') {
      await service.importLocal(platform, name || '本机账号', path); setNotice('已导入本机账号，原客户端的登录不变。');
    } else if (dialog === 'cc-switch') {
      const result = await service.importCcSwitch(platform, path);
      setNotice(`已导入 ${result.accounts.length} 个账号，跳过 ${result.skipped} 个。${result.warnings.length ? '\n' + result.warnings.join('\n') : ''}`);
    } else if (dialog === 'login' || dialog === 'api') {
      const account = await service.createAccount(platform, name, dialog === 'api' ? api : null);
      setDialog(null); setApi((value) => ({ ...value, apiKey: '' }));
      if (dialog === 'login') {
        if (platform === 'kimi') {
          setNotice('已在浏览器打开 Kimi 授权页，请完成授权后回到此处…');
          await service.browserLogin(platform, account.id);
          setNotice('Kimi 授权完成，账号已登录。');
        } else {
          await service.launchAccount(platform, account.id, true);
          setNotice(`账号已创建，登录终端已打开。${spec.loginHint}完成后点击「刷新登录状态」。`);
        }
      } else setNotice('API 账号已保存。点击「切换并启动」使用此账号。');
    }
    setDialog(null); setApi((value) => ({ ...value, apiKey: '' }));
  }, true);

  const launch = (account: CliAccount, login: boolean) => run(async () => {
    await service.launchAccount(platform, account.id, login, workingDir);
    setNotice(login ? `${spec.loginHint}完成后点击「刷新登录状态」。` : `已为「${account.name}」打开独立客户端。其他账号可继续运行。`);
  }, true);

  const importBackup = () => run(async () => {
    const selected = await open({ multiple: false, filters: [{ name: '账号备份', extensions: ['json'] }] });
    if (typeof selected !== 'string') return;
    const accounts = await service.importFromJson(platform, await readTextFile(selected));
    setNotice(`已导入 ${accounts.length} 个账号。`);
  }, true);
  const exportBackup = () => run(async () => {
    const selected = await save({ defaultPath: `${platform}-accounts.json`, filters: [{ name: '账号备份（包含凭据）', extensions: ['json'] }] });
    if (!selected) return;
    const json = await service.exportAccounts(platform, state.accounts.map((a) => a.id));
    await invoke('save_text_file', { path: selected, content: json }); setNotice('账号备份已导出，其中包含登录凭据，请妥善保管。');
  });
  const accounts = useMemo(() => state.accounts.filter((a) => a.name.toLowerCase().includes(query.trim().toLowerCase())).sort((a, b) =>
    Number(b.id === state.currentAccountId) - Number(a.id === state.currentAccountId) || (b.lastUsed ?? b.createdAt) - (a.lastUsed ?? a.createdAt)), [state, query]);
  const titles: Record<Exclude<Dialog, null>, string> = { login: '登录新账号', api: '添加 API Key 账号', local: '导入本机登录', 'cc-switch': '从 CC Switch 导入', settings: '客户端设置', rename: '重命名账号', remove: '移除账号' };

  return <main className="main-content cli-accounts-page">
    <header className="cli-accounts-heading">
      <div className="cli-platform-title">{renderPlatformIcon(platform, 30)}<div><h1>{spec.name}</h1><p>多账号管理 · {state.accounts.length} 个账号</p></div></div>
      <div className="cli-actions"><button disabled={busy} onClick={() => show('settings')}><Settings2 size={16} />客户端设置</button><button disabled={busy} onClick={() => run(async () => {})}><RefreshCw size={16} className={busy ? 'spin' : ''} />刷新登录状态</button></div>
    </header>
    <section className="cli-account-guide">
      <strong>每个账号独立登录，可同时使用多个账号</strong>
      <p>通过官方客户端完成登录，凭据保存在本机专属目录。切换会为所选账号打开终端；已打开的其他账号继续运行。登录后返回此页面刷新状态。</p>
      <p className="cli-muted">OpenCode、OpenClaw、Hermes、Pi 和 Oh My Pi 的账号可连接不同模型服务商。状态表示本机是否检测到凭据。</p>
    </section>
    {!loading && !state.executable && <div className="cli-inline-warning">尚未检测到 {spec.command}。安装对应客户端后，在「客户端设置」中选择可执行文件；也可先导入或保存账号。</div>}
    {error && !dialog && <div className="cli-message error" role="alert">{error}</div>}
    {notice && <div className="cli-message" role="status">{notice}</div>}
    <div className="cli-toolbar">
      <div className="cli-actions"><button className="primary" disabled={busy} onClick={() => show('login')}><Plus size={16} />登录新账号</button><button disabled={busy} onClick={() => show('api')}><KeyRound size={16} />API Key</button><button disabled={busy} onClick={() => useCodexPelicanStore.getState().openForPlatform(platform, [])}><Bird size={16} />账号测智</button><button disabled={busy} onClick={() => show('local')}><FolderOpen size={16} />导入本机</button><button disabled={busy} onClick={() => show('cc-switch')}>从 CC Switch 导入</button><button disabled={busy} onClick={importBackup}><Upload size={16} />导入备份</button><button disabled={busy || !state.accounts.length} onClick={exportBackup}><Download size={16} />导出备份</button></div>
      <label className="cli-search"><Search size={16} /><input aria-label="搜索账号" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="搜索账号名称…" /></label>
    </div>
    <div className="cli-workspace"><label htmlFor={`cli-working-${platform}`}>启动工作目录</label><input id={`cli-working-${platform}`} value={workingDir} onChange={(e) => setWorkingDir(e.target.value)} placeholder="留空使用此账号的独立工作目录" /><button disabled={busy} onClick={() => run(async () => { const dir = await open({ directory: true, multiple: false }); if (typeof dir === 'string') setWorkingDir(dir); })}><FolderOpen size={16} />选择目录</button></div>
    {loading ? <div className="cli-empty" role="status">正在加载账号…</div> : accounts.length === 0 ? <div className="cli-empty"><LogIn size={36} /><h2>{query ? '未找到匹配的账号' : `添加第一个 ${spec.name} 账号`}</h2><p>{query ? '试试其他名称。' : '登录新账号、添加 API Key，或导入已有配置。可以重复添加多个账号。'}</p></div> : <div className="cli-account-grid">
      {accounts.map((account) => <article key={account.id} className={`cli-account-card ${state.currentAccountId === account.id ? 'current' : ''}`}>
        <div className="cli-card-title"><h2 title={account.name}>{account.name}</h2>{state.currentAccountId === account.id && <span className="cli-badge">最近使用</span>}</div>
        <div className="cli-card-meta"><span className={`cli-status ${account.credentialStatus}`}>{account.credentialStatus === 'detected' ? '已检测到凭据' : account.credentialStatus === 'client_managed' ? '登录状态由客户端管理' : '待登录 / 待配置'}</span><span>{({ login: '官方登录', api_key: 'API Key', cc_switch: 'CC Switch', local: '本机导入', import: '备份导入' })[account.source]}</span></div>
        <p className="cli-card-path" title={account.profileDir}>{account.profileDir}</p>
        <p className="cli-muted">{account.lastUsed ? `最近启动：${new Date(account.lastUsed * 1000).toLocaleString()}` : `添加于 ${new Date(account.createdAt * 1000).toLocaleDateString()}`}</p>
        <div className="cli-actions"><button className="primary" disabled={busy} onClick={() => launch(account, false)}><Play size={15} />切换并启动</button><button disabled={busy} onClick={() => launch(account, true)}><LogIn size={15} />登录</button></div>
        <div className="cli-card-secondary"><button disabled={busy} onClick={() => show('rename', account)}><Pencil size={14} />重命名</button><button disabled={busy} onClick={() => run(async () => { await invoke('open_folder', { path: account.profileDir }); })}><FolderOpen size={14} />账号目录</button><button disabled={busy} onClick={() => show('remove', account)}><Trash2 size={14} />移除</button></div>
      </article>)}
    </div>}
    <dialog ref={dialogRef} className="cli-dialog" aria-labelledby="cli-dialog-title" onCancel={(e) => { e.preventDefault(); close(); }}>
      {dialog && <form onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <div className="cli-dialog-heading"><h2 id="cli-dialog-title">{titles[dialog]}</h2><button type="button" aria-label="关闭" disabled={busy} onClick={close}><X size={20} /></button></div>
        {error && <div className="cli-message error" role="alert">{error}</div>}
        {['login', 'api', 'local', 'rename'].includes(dialog) && <label>账号名称<input autoFocus required={dialog !== 'local'} maxLength={100} value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：个人账号、工作账号" /></label>}
        {dialog === 'login' && <p>{spec.loginHint}每次添加均使用新目录，不会退出其他账号。</p>}
        {dialog === 'api' && <>
          <label>API 协议<select value={api.protocol} disabled={platform === 'gemini' || platform === 'hermes'} onChange={(e) => setApi({ ...api, protocol: e.target.value as CliApiInput['protocol'] })}><option value="openai">OpenAI 兼容</option><option value="anthropic">Anthropic</option><option value="gemini">Gemini</option>{platform === 'kimi' && <option value="kimi">Kimi</option>}</select></label>
          <label>API 地址<input required type="url" value={api.baseUrl} onChange={(e) => setApi({ ...api, baseUrl: e.target.value })} placeholder="https://api.example.com/v1" /></label>
          <label>API Key<input required type="password" autoComplete="off" value={api.apiKey} onChange={(e) => setApi({ ...api, apiKey: e.target.value })} /></label>
          <label>模型 ID<input required value={api.model} onChange={(e) => setApi({ ...api, model: e.target.value })} placeholder="填写服务商提供的完整模型 ID" /></label>
        </>}
        {dialog === 'local' && <><p>默认读取本机 {spec.name} 登录与配置，复制到独立账号目录。也可指定配置目录。</p><label>配置目录（可选）<input value={path} onChange={(e) => setPath(e.target.value)} placeholder="留空自动检测本机目录" /></label><button type="button" disabled={busy} onClick={() => choose(true)}>选择目录</button></>}
        {dialog === 'cc-switch' && <><p>只读导入此平台的供应商配置。默认读取用户目录下的 .cc-switch/cc-switch.db；程序安装目录与数据目录不同。重复导入自动跳过已有记录，官方 OAuth 登录需在新目录重新授权。</p><label>CC Switch 数据库（可选）<input value={path} onChange={(e) => setPath(e.target.value)} placeholder="留空自动查找 cc-switch.db" /></label><button type="button" disabled={busy} onClick={() => choose(false, true)}>选择数据库</button></>}
        {dialog === 'settings' && <><p>已检测路径：{state.executable || '未找到'}</p><label>{spec.name} 可执行文件<input value={path} onChange={(e) => setPath(e.target.value)} placeholder="留空从 PATH 自动检测" /></label><button type="button" disabled={busy} onClick={() => choose(false)}>选择可执行文件</button></>}
        {dialog === 'remove' && <><p>将「{target?.name}」从账号列表移除？本地凭据和会话目录会保留，正在运行的客户端不受影响。</p><p className="cli-card-path">{target?.profileDir}</p></>}
        <div className="cli-dialog-footer"><button type="button" disabled={busy} onClick={close}>取消</button><button className="primary" disabled={busy || (dialog === 'login' && !state.executable)} type="submit">{busy ? '处理中…' : dialog === 'login' ? '创建并登录' : dialog === 'remove' ? '移除' : '确认'}</button></div>
      </form>}
    </dialog>
  </main>;
}
