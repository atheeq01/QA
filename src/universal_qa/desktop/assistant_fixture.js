(() => {
  const main = document.createElement('main');
  const log = document.createElement('div');
  log.setAttribute('role', 'log');
  const add = (role, text) => {
    const item = document.createElement('div');
    item.dataset.role = role;
    item.textContent = text;
    log.appendChild(item);
  };
  add('assistant', 'Previous assistant message');
  const form = document.createElement('div');
  const input = document.createElement('textarea');
  input.setAttribute('aria-label', 'Chat message');
  const send = document.createElement('button');
  send.type = 'submit';
  send.textContent = 'Send';
  send.addEventListener('click', (e) => {
    e.preventDefault();
    const text = input.value.trim();
    if (!text) return;
    add('user', text);
    input.value = '';
    if (text.startsWith('Create order for ')) {
      const customer = document.querySelector('[data-testid=form-customer]');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
      setter.call(customer, text.slice('Create order for '.length));
      customer.dispatchEvent(new Event('input', { bubbles: true }));
      setTimeout(() => document.querySelector('[data-testid=form-submit]').click(), 80);
      return;
    }
    setTimeout(() => add('assistant', text.split(': ').at(-1)), 300);
  });
  const tools = document.createElement('div');
  tools.append(send);
  form.append(input, tools);
  main.append(log, form);
  document.body.prepend(main);
  return true;
})()
