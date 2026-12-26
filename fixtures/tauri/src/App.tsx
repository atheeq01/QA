import { useRef, useState } from 'react';

interface TauriInternals {
  invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

async function invokeTauri<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const api = window.__TAURI_INTERNALS__;
  if (!api || typeof api.invoke !== 'function') {
    throw new Error('Tauri IPC runtime unavailable');
  }
  return api.invoke<T>(cmd, args);
}

export default function App() {
  const [username, setUsername] = useState('qa_user');
  const [password, setPassword] = useState('');
  const [loginStatus, setLoginStatus] = useState('signed_out');

  const [query, setQuery] = useState('Customer');
  const [department, setDepartment] = useState('');
  const [searchResults, setSearchResults] = useState<Array<{ id: string; name: string; department: string }>>([]);

  const [customerName, setCustomerName] = useState('Customer Alpha');
  const [orderDept, setOrderDept] = useState('qa');
  const [amountMinor, setAmountMinor] = useState('10000');
  const [seedWrongTotal, setSeedWrongTotal] = useState(false);
  const [formResult, setFormResult] = useState('');
  const orderRequest = useRef<{ input: string; id: string } | null>(null);

  const [dialogStatus, setDialogStatus] = useState('idle');
  const [errorBanner, setErrorBanner] = useState('');

  async function handleLogin(e: React.FormEvent) {
    e.preventDefault();
    setErrorBanner('');
    try {
      const res = await invokeTauri<{ authenticated: boolean; user: string }>('ipc_login', {
        username,
        password,
        stepId: 'tauri_login',
        traceId: 'trace-tauri-login',
      });
      setLoginStatus(res.authenticated ? `authenticated:${res.user}` : 'rejected');
    } catch (err) {
      setLoginStatus('rejected');
      setErrorBanner(String(err));
    }
  }

  async function handleSearch(e: React.FormEvent) {
    e.preventDefault();
    setErrorBanner('');
    try {
      const res = await invokeTauri<{ items: Array<{ id: string; name: string; department: string }> }>('ipc_search', {
        query,
        department: department || null,
        stepId: 'tauri_search',
        traceId: 'trace-tauri-search',
      });
      setSearchResults(res.items || []);
    } catch (err) {
      setErrorBanner(String(err));
    }
  }

  async function handleSubmitOrder(e: React.FormEvent) {
    e.preventDefault();
    setErrorBanner('');
    setFormResult('');
    const input = JSON.stringify([customerName, orderDept, amountMinor, seedWrongTotal]);
    if (orderRequest.current?.input !== input) {
      orderRequest.current = { input, id: crypto.randomUUID() };
    }
    const operationId = orderRequest.current.id;
    try {
      const res = await invokeTauri<{ order_id: string; display_total_minor: number; order_count: number }>(
        'ipc_submit_form',
        {
          customerName,
          department: orderDept,
          amountMinor: Number(amountMinor) || 0,
          seedWrongTotal,
          operationId,
          stepId: 'tauri_submit_form',
          traceId: seedWrongTotal ? 'trace-tauri-wrong-total' : 'trace-tauri-submit',
        },
      );
      if (orderRequest.current?.id === operationId) {
        setFormResult(`saved:${res.order_id}:total=${res.display_total_minor}:count=${res.order_count}`);
      }
    } catch (err) {
      if (orderRequest.current?.id === operationId) setErrorBanner(String(err));
    }
  }

  async function handleNativeDialog() {
    setErrorBanner('');
    try {
      const res = await invokeTauri<{ shown: boolean; title: string }>('ipc_native_dialog', {
        title: 'QA Forge Native Dialog',
        message: 'Synthetic Tauri native dialog check',
      });
      setDialogStatus(res.shown ? `shown:${res.title}` : 'closed');
    } catch (err) {
      setErrorBanner(String(err));
    }
  }

  async function handleSeedPersistenceDefect() {
    setErrorBanner('');
    try {
      await invokeTauri('ipc_seed_fault', {
        mode: 'persistence_defect',
        stepId: 'tauri_seed_persistence',
        traceId: 'trace-tauri-persistence',
      });
    } catch (err) {
      setErrorBanner(String(err));
    }
  }

  async function handleSeedMalformedMcp() {
    setErrorBanner('');
    try {
      await invokeTauri('ipc_seed_fault', {
        mode: 'malformed',
        stepId: 'tauri_seed_malformed',
        traceId: 'trace-tauri-malformed',
      });
    } catch (err) {
      setErrorBanner(String(err));
    }
  }

  async function handleCrashTargetMcp() {
    setErrorBanner('');
    try {
      await invokeTauri('ipc_seed_fault', {
        mode: 'crash',
        stepId: 'tauri_crash_target_mcp',
        traceId: 'trace-tauri-crash',
      });
    } catch (err) {
      setErrorBanner(String(err));
    }
  }

  return (
    <main style={{ fontFamily: 'system-ui, sans-serif', padding: 16, maxWidth: 820 }}>
      <h1 data-testid="tauri-app-ready">QA Forge Tauri Fixture</h1>
      {errorBanner && (
        <div role="alert" data-testid="error-banner" style={{ color: '#991b1b', background: '#fee2e2', padding: 8, marginBottom: 12 }}>
          {errorBanner}
        </div>
      )}

      <section style={{ marginBottom: 16 }}>
        <h2>Login</h2>
        <form onSubmit={handleLogin}>
          <input
            aria-label="Username"
            data-testid="login-username"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
          />
          <input
            aria-label="Password"
            data-testid="login-password"
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
          <button type="submit" data-testid="login-submit">Sign In</button>
        </form>
        <div data-testid="login-status">{loginStatus}</div>
      </section>

      <section style={{ marginBottom: 16 }}>
        <h2>Search</h2>
        <form onSubmit={handleSearch}>
          <input aria-label="Query" data-testid="search-query" value={query} onChange={(e) => setQuery(e.target.value)} />
          <input aria-label="Department" data-testid="search-department" value={department} onChange={(e) => setDepartment(e.target.value)} />
          <button type="submit" data-testid="search-submit">Search</button>
        </form>
        <ul data-testid="search-results">
          {searchResults.map((item) => (
            <li key={item.id}>{item.name} ({item.department})</li>
          ))}
        </ul>
      </section>

      <section style={{ marginBottom: 16 }}>
        <h2>Order Form</h2>
        <form onSubmit={handleSubmitOrder}>
          <input aria-label="Customer" data-testid="form-customer" value={customerName} onChange={(e) => setCustomerName(e.target.value)} />
          <input aria-label="Order Department" data-testid="form-department" value={orderDept} onChange={(e) => setOrderDept(e.target.value)} />
          <input aria-label="Amount Minor" data-testid="form-amount" type="number" value={amountMinor} onChange={(e) => setAmountMinor(e.target.value)} />
          {import.meta.env.DEV && (
            <label style={{ marginLeft: 8 }}>
              <input
                type="checkbox"
                data-testid="form-seed-wrong-total"
                checked={seedWrongTotal}
                onChange={(e) => setSeedWrongTotal(e.target.checked)}
              />
              Seed wrong persisted total
            </label>
          )}
          <button type="submit" data-testid="form-submit">Submit Order</button>
          <button type="button" data-testid="form-new-order" onClick={() => { orderRequest.current = null; setFormResult(''); }}>Start new order</button>
        </form>
        <div data-testid="form-result">{formResult}</div>
      </section>

      <section style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <button type="button" data-testid="native-dialog-btn" onClick={handleNativeDialog}>Open Native Dialog</button>
        <span data-testid="native-dialog-status">{dialogStatus}</span>
        {import.meta.env.DEV && (
          <>
            <button type="button" data-testid="seed-persistence-btn" onClick={handleSeedPersistenceDefect}>Seed Persistence Defect</button>
            <button type="button" data-testid="seed-malformed-btn" onClick={handleSeedMalformedMcp}>Seed Malformed MCP</button>
            <button type="button" data-testid="crash-target-btn" onClick={handleCrashTargetMcp}>Crash Target MCP</button>
          </>
        )}
      </section>
    </main>
  );
}
