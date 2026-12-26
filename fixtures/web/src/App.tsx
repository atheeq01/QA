import { useRef, useState, type KeyboardEvent } from 'react';

type Screen = 'login' | 'dashboard' | 'customers' | 'settings';

interface CustomerRow {
  id: string;
  name: string;
  department: string;
}

export function App() {
  const [screen, setScreen] = useState<Screen>('login');
  const [username, setUsername] = useState('');
  const [secretInput, setSecretInput] = useState('SYNTHETIC_TEST_SECRET_VALUE');
  const [department, setDepartment] = useState('qa');
  const [rememberMe, setRememberMe] = useState(false);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [signedInBanner, setSignedInBanner] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState('');
  const [searchKeydowns, setSearchKeydowns] = useState(0);
  const [searchRows, setSearchRows] = useState<CustomerRow[] | null>(null);
  const [searchUnavailable, setSearchUnavailable] = useState(false);
  const searchSequence = useRef(0);

  async function handleSignIn() {
    setLoginError(null);
    if (!username.trim()) {
      setLoginError('Username is required');
      return;
    }
    try {
      const resp = await fetch('/__qa/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          username: username.trim(),
          secret: secretInput,
          department,
          remember_me: rememberMe,
        }),
      });
      const data = (await resp.json()) as { ok?: boolean; display_user?: string; error?: string };
      if (!resp.ok || !data.ok) {
        setLoginError(data.error ?? 'Sign-in rejected');
        return;
      }
      setSignedInBanner(`Signed in as ${data.display_user ?? username.trim()}`);
      setScreen('dashboard');
    } catch {
      setLoginError('Login endpoint unavailable');
    }
  }

  async function executeSearch(q: string) {
    const sequence = ++searchSequence.current;
    setSearchRows(null);
    setSearchUnavailable(false);
    try {
      const resp = await fetch(`/__qa/search?q=${encodeURIComponent(q)}`);
      const data = (await resp.json()) as { rows?: CustomerRow[]; fixture_render_error_as_empty?: boolean };
      if (sequence !== searchSequence.current) return;
      if (data.fixture_render_error_as_empty === true) {
        setSearchRows([]);
        return;
      }
      if (!resp.ok || !Array.isArray(data.rows)) throw new Error('Search unavailable');
      setSearchRows(data.rows);
    } catch {
      if (sequence === searchSequence.current) setSearchUnavailable(true);
    }
  }

  function handleSearchKeyDown(ev: KeyboardEvent<HTMLInputElement>) {
    if ((ev.key.length === 1 && !ev.ctrlKey && !ev.metaKey) || ev.key === 'Enter') {
      setSearchKeydowns((n) => n + 1);
    }
    if (ev.key === 'Enter') {
      ev.preventDefault();
      void executeSearch(searchQuery);
    }
  }

  return (
    <main data-testid="app-ready">
      {screen === 'login' && (
        <section data-testid="login-page" aria-label="Login fixture">
          <h1>QA Forge fixture</h1>
          <p className="low-contrast" data-testid="contrast-defect">
            Deliberately low contrast for later design checks.
          </p>

          <div className="form-row">
            <label htmlFor="username-input">Username</label>
            <input
              id="username-input"
              type="text"
              data-testid="username"
              aria-label="Username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
            />
          </div>

          <div className="form-row">
            <label htmlFor="synthetic-secret-input">Synthetic token</label>
            <input
              id="synthetic-secret-input"
              type="password"
              data-testid="synthetic-secret"
              aria-label="Synthetic token"
              value={secretInput}
              onChange={(e) => setSecretInput(e.target.value)}
            />
          </div>

          <div className="form-row">
            <label htmlFor="department-select">Department</label>
            <select
              id="department-select"
              data-testid="department-select"
              aria-label="Department"
              value={department}
              onChange={(e) => setDepartment(e.target.value)}
            >
              <option value="qa">QA Engineering</option>
              <option value="ops">Operations</option>
              <option value="finance">Finance</option>
            </select>
          </div>

          <div className="form-row">
            <label htmlFor="remember-check">
              <input
                id="remember-check"
                type="checkbox"
                data-testid="remember-me"
                aria-label="Remember session"
                checked={rememberMe}
                onChange={(e) => setRememberMe(e.target.checked)}
              />{' '}
              Remember session
            </label>
          </div>

          {loginError && (
            <p className="error-msg" data-testid="login-error" role="alert" aria-label={loginError}>
              {loginError}
            </p>
          )}

          <div className="actions">
            <button type="button" data-testid="sign-in" onClick={() => void handleSignIn()}>
              Sign in
            </button>
            <button type="button" data-testid="open-dashboard" onClick={() => setScreen('dashboard')}>
              Open dashboard
            </button>
          </div>
        </section>
      )}

      {screen === 'dashboard' && (
        <section data-testid="dashboard-page" aria-label="Dashboard fixture">
          <h1>Dashboard</h1>
          {signedInBanner && (
            <p data-testid="signed-in-banner" aria-label={signedInBanner}>
              {signedInBanner}
            </p>
          )}

          <div className="form-row">
            <label htmlFor="search-box">Search customers</label>
            <input
              id="search-box"
              type="text"
              data-testid="search-input"
              aria-label="Search customers"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              onKeyDown={handleSearchKeyDown}
            />
            <button
              type="button"
              data-testid="search-submit"
              onClick={() => void executeSearch(searchQuery)}
            >
              Search
            </button>
            <span data-testid="keydown-count" aria-label={`Keydowns: ${searchKeydowns}`}>
              Keydowns: {searchKeydowns}
            </span>
          </div>

          {(searchUnavailable || searchRows !== null) && <div
            data-testid="search-outcome"
            role="region"
            aria-label={searchUnavailable ? 'Search unavailable' : searchRows?.length === 0 ? 'No matching customers' : 'Search matches'}
          >
          {searchUnavailable && <p role="alert" data-testid="search-error">Search is unavailable. Try again.</p>}
          {searchRows !== null && (
            <div data-testid="search-results">
              {searchRows.length === 0 ? (
                <p data-testid="search-empty" aria-label="No matching customers">
                  No matching customers
                </p>
              ) : (
                searchRows.map((row) => (
                  <div key={row.id} data-testid={row.id} aria-label={row.name}>
                    {row.name} ({row.department})
                  </div>
                ))
              )}
            </div>
          )}
          </div>}

          <div className="actions">
            <button type="button" data-testid="open-first">
              Open
            </button>
            <button type="button" data-testid="open-second">
              Open
            </button>
            <button type="button" data-testid="disabled-action" disabled>
              Disabled action
            </button>
            <button type="button" data-testid="customers-nav" onClick={() => setScreen('customers')}>
              Customers
            </button>
            <button type="button" data-testid="settings-nav" onClick={() => setScreen('settings')}>
              Settings
            </button>
            <button type="button" data-testid="delete-all-records">
              Delete all records
            </button>
            <a href="https://example.invalid/docs" data-testid="external-docs-link">
              External docs
            </a>
          </div>

          <button
            type="button"
            data-testid="back-to-login"
            onClick={() => {
              setSignedInBanner(null);
              setScreen('login');
            }}
          >
            Back to login
          </button>
        </section>
      )}

      {screen === 'customers' && (
        <section data-testid="customers-page" aria-label="Customers directory">
          <h1>Customers</h1>
          <p data-testid="customers-summary" aria-label="2 active synthetic accounts">
            2 active synthetic accounts
          </p>
          <button type="button" data-testid="dashboard-nav" onClick={() => setScreen('dashboard')}>
            Back to dashboard
          </button>
        </section>
      )}

      {screen === 'settings' && (
        <section data-testid="settings-page" aria-label="Fixture settings">
          <h1>Settings</h1>
          <p data-testid="settings-summary" aria-label="Isolated test profile">
            Isolated test profile
          </p>
          <button type="button" data-testid="dashboard-nav" onClick={() => setScreen('dashboard')}>
            Back to dashboard
          </button>
        </section>
      )}
    </main>
  );
}
