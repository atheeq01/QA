(() => {
  let creds = null;
  const el = (tag, props = {}, children = []) => {
    const node = Object.assign(document.createElement(tag), props);
    node.append(...children);
    return node;
  };
  const field = (label, type, ac) => {
    const input = el('input', { type, autocomplete: ac, required: true });
    return [el('label', {}, [label, input]), input];
  };
  const renderDashboard = () => {
    history.replaceState(null, '', '#/dashboard');
    const out = el('button', { type: 'button', textContent: 'Logout' });
    out.addEventListener('click', () => {
      window.logoutCount = (window.logoutCount || 0) + 1;
      renderLogin();
    });
    document.body.replaceChildren(el('main', {}, [el('h1', { textContent: 'Operational Dashboard' }), out]));
  };
  const renderLogin = () => {
    history.replaceState(null, '', '#/login');
    const decoy = el('a', { href: '#/dashboard', textContent: 'Dashboard' });
    decoy.addEventListener('click', (e) => e.preventDefault());
    const nav = el('nav', {}, [decoy]);
    const [uWrap, u] = field('Username', 'text', 'username');
    const [pWrap, p] = field('Password', 'password', 'current-password');
    const btn = el('button', { type: 'submit', textContent: 'Sign in' });
    const form = el('form', {}, [uWrap, pWrap, btn]);
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      if (creds && u.value === creds.u && p.value === creds.p) {
        window.loginCount = (window.loginCount || 0) + 1;
        renderDashboard();
      } else {
        window.rejectedCount = (window.rejectedCount || 0) + 1;
      }
    });
    document.body.replaceChildren(el('main', {}, [nav, el('h1', { textContent: 'Sign in' }), form]));
  };
  const [uWrap, u] = field('Username', 'text', 'username');
  const [p1Wrap, p1] = field('Password', 'password', 'new-password');
  const [p2Wrap, p2] = field('Confirm Password', 'password', 'new-password');
  const submit = el('button', { type: 'submit', textContent: 'Complete Setup & Sign In', disabled: true });
  const sync = () => { submit.disabled = !(p1.value.length >= 12 && p1.value === p2.value); };
  p1.addEventListener('input', sync);
  p2.addEventListener('input', sync);
  const form = el('form', {}, [uWrap, p1Wrap, p2Wrap, submit]);
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    if (p1.value.length < 12 || p1.value !== p2.value) return;
    creds = { u: u.value, p: p1.value };
    window.setupCount = (window.setupCount || 0) + 1;
    if (typeof window.onSyntheticSetup === 'function') window.onSyntheticSetup(u.value);
    renderDashboard();
  });
  document.body.replaceChildren(el('main', {}, [el('h1', { textContent: 'Create Admin Account' }), form]));
  return true;
})()
