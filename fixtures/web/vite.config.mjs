const EXPECTED_SYNTHETIC_PASS = 'SYNTHETIC_VALID_PASS_2026';

const CUSTOMERS = [
  { id: 'customer-alpha-row', name: 'Customer Alpha', department: 'qa' },
  { id: 'customer-beta-row', name: 'Customer Beta', department: 'ops' },
  { id: 'customer-cafe-row', name: 'Café 日本語', department: 'qa' },
];

function createQaFixturePlugin() {
  const state = {
    authenticated: false,
    authenticated_user: null,
    department: null,
    remember_me: false,
    broken_mode: null,
    last_search: null,
  };

  function sendJson(res, statusCode, payload) {
    const body = JSON.stringify(payload);
    res.statusCode = statusCode;
    res.setHeader('Content-Type', 'application/json');
    res.setHeader('Cache-Control', 'no-store');
    res.end(body);
  }

  function readJsonBody(req) {
    return new Promise((resolve, reject) => {
      let raw = '';
      req.on('data', (chunk) => {
        raw += chunk.toString('utf8');
        if (raw.length > 16384) {
          reject(new Error('request body too large'));
        }
      });
      req.on('end', () => {
        if (!raw.trim()) {
          resolve({});
          return;
        }
        try {
          resolve(JSON.parse(raw));
        } catch (err) {
          reject(err);
        }
      });
      req.on('error', reject);
    });
  }

  const runNonce =
    typeof process.env.QA_FORGE_RUN_NONCE === 'string' &&
    process.env.QA_FORGE_RUN_NONCE.length > 0 &&
    process.env.QA_FORGE_RUN_NONCE.length <= 128
      ? process.env.QA_FORGE_RUN_NONCE
      : null;

  return {
    name: 'qa-forge-synthetic-oracle',
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const rawUrl = req.url || '/';
        const parsed = new URL(rawUrl, 'http://127.0.0.1:4173');

        if (req.method === 'GET' && parsed.pathname === '/__qa/health') {
          sendJson(res, 200, {
            status: 'ok',
            broken_mode: state.broken_mode,
            run_nonce: runNonce,
          });
          return;
        }

        if (req.method === 'GET' && parsed.pathname === '/__qa/identity') {
          sendJson(res, 200, {
            authenticated: state.authenticated,
            authenticated_user: state.authenticated_user,
            department: state.department,
            remember_me: state.remember_me,
            broken_mode: state.broken_mode,
          });
          return;
        }

        if (req.method === 'POST' && parsed.pathname === '/__qa/reset') {
          try {
            const body = await readJsonBody(req);
            const mode = typeof body.broken_mode === 'string' ? body.broken_mode : null;
            state.authenticated = false;
            state.authenticated_user = null;
            state.department = null;
            state.remember_me = false;
            state.broken_mode = mode;
            state.last_search = null;
            if (mode === 'emit_handled_error') {
              const stepTag =
                typeof body.step_id === 'string' && body.step_id ? ` step_id=${body.step_id}` : '';
              process.stderr.write(
                `[ERROR] [qa-fixture]${stepTag} synthetic handled backend exception code=E_SYNTH_500\n`,
              );
            }
            sendJson(res, 200, { reset: true, broken_mode: state.broken_mode });
          } catch {
            sendJson(res, 400, { reset: false, error: 'invalid reset payload' });
          }
          return;
        }

        if (req.method === 'POST' && parsed.pathname === '/__qa/login') {
          try {
            const body = await readJsonBody(req);
            const username = typeof body.username === 'string' ? body.username.trim() : '';
            const secret = typeof body.secret === 'string' ? body.secret : '';
            const department = typeof body.department === 'string' ? body.department : 'qa';
            const rememberMe = Boolean(body.remember_me);

            if (!username) {
              sendJson(res, 400, { ok: false, error: 'Username is required' });
              return;
            }
            if (secret !== EXPECTED_SYNTHETIC_PASS) {
              state.authenticated = false;
              state.authenticated_user = null;
              sendJson(res, 401, { ok: false, error: 'Sign-in rejected' });
              return;
            }

            state.authenticated = true;
            state.authenticated_user =
              state.broken_mode === 'wrong_identity' ? 'impostor-wrong-user' : username;
            state.department = department;
            state.remember_me = rememberMe;
            sendJson(res, 200, { ok: true, display_user: username, department });
          } catch {
            sendJson(res, 400, { ok: false, error: 'Malformed login request' });
          }
          return;
        }

        if (req.method === 'GET' && parsed.pathname === '/__qa/search-observation') {
          sendJson(res, 200, { search: state.last_search, run_nonce: runNonce });
          return;
        }

        if (req.method === 'GET' && parsed.pathname === '/__qa/search') {
          const query = (parsed.searchParams.get('q') || '').trim().toLowerCase();
          if (state.broken_mode === 'search_error' || state.broken_mode === 'search_error_hidden') {
            state.last_search = { query, response_status: 503, row_count: null };
            sendJson(res, 503, { error: 'unavailable', fixture_render_error_as_empty: state.broken_mode === 'search_error_hidden' });
            return;
          }
          if (state.broken_mode === 'broken_search') {
            state.last_search = { query, response_status: 200, row_count: 0 };
            sendJson(res, 200, { rows: [] });
            return;
          }
          if (state.broken_mode === 'slow_search') {
            await new Promise((resolve) => setTimeout(resolve, 350));
          }
          const rows = CUSTOMERS.filter((item) =>
            item.name.toLowerCase().includes(query),
          );
          state.last_search = { query, response_status: 200, row_count: rows.length };
          sendJson(res, 200, { rows });
          return;
        }

        next();
      });
    },
  };
}

export default {
  plugins: [createQaFixturePlugin()],
};
