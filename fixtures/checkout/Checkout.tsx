import { useState, type FormEvent } from 'react';

interface QuoteResult {
  discount_minor: number;
  shipping_minor: number;
  tax_minor: number;
  total_minor: number;
}

function jsonPost(body: unknown): RequestInit {
  return {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  };
}

async function readJson<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err.error || err.message || `Request failed (${res.status})`);
  }
  return res.json() as Promise<T>;
}

export default function Checkout() {
  const [alias, setAlias] = useState('');
  const [code, setCode] = useState('');
  const [hasAccess, setHasAccess] = useState(false);
  const [accessError, setAccessError] = useState('');
  const [subtotalMinor, setSubtotalMinor] = useState('');
  const [quantity, setQuantity] = useState('1');
  const [member, setMember] = useState(false);
  const [coupon, setCoupon] = useState(false);
  const [express, setExpress] = useState(false);
  const [zone, setZone] = useState('1');
  const [quote, setQuote] = useState<QuoteResult | null>(null);
  const [quoteError, setQuoteError] = useState('');

  async function handleAccess(e: FormEvent) {
    e.preventDefault();
    setAccessError('');
    try {
      await readJson(await fetch('/api/access', jsonPost({ alias, code })));
      setHasAccess(true);
    } catch (err) {
      setHasAccess(false);
      setAccessError(err instanceof Error ? err.message : 'Access request failed');
    }
  }

  async function handleQuote(e: FormEvent) {
    e.preventDefault();
    setQuoteError('');
    try {
      const data = await readJson<QuoteResult>(await fetch('/api/quote', jsonPost({
        subtotal_minor: Number(subtotalMinor),
        quantity: Number(quantity),
        member,
        coupon,
        express,
        zone: Number(zone),
      })));
      setQuote(data);
    } catch (err) {
      setQuote(null);
      setQuoteError(err instanceof Error ? err.message : 'Quote request failed');
    }
  }

  return (
    <main data-testid="app-ready">
      <h1>{hasAccess ? 'Workshop Checkout — Access Granted' : 'Workshop Checkout'}</h1>
      <form data-testid="workshop-access" onSubmit={handleAccess}>
        <label htmlFor="member-alias">Member Alias</label>
        <input id="member-alias" data-testid="member-alias" type="text" value={alias} onChange={(e) => setAlias(e.target.value)} required />
        <label htmlFor="access-code">Access Code</label>
        <input id="access-code" data-testid="access-code" type="password" value={code} onChange={(e) => setCode(e.target.value)} required />
        <button type="submit" data-testid="enter-workshop">Enter Workshop</button>
        {accessError && <p role="alert" data-testid="access-error">{accessError}</p>}
      </form>
      <form data-testid="quote-form" onSubmit={handleQuote}>
        <label htmlFor="subtotal-minor">Subtotal (minor)</label>
        <input id="subtotal-minor" data-testid="subtotal-minor" type="number" min="0" value={subtotalMinor} onChange={(e) => setSubtotalMinor(e.target.value)} required />
        <label htmlFor="quantity">Quantity</label>
        <input id="quantity" data-testid="quantity" type="number" min="1" value={quantity} onChange={(e) => setQuantity(e.target.value)} required />
        <label htmlFor="member">Member</label>
        <input id="member" data-testid="member" type="checkbox" checked={member} onChange={(e) => setMember(e.target.checked)} />
        <label htmlFor="coupon">Coupon</label>
        <input id="coupon" data-testid="coupon" type="checkbox" checked={coupon} onChange={(e) => setCoupon(e.target.checked)} />
        <label htmlFor="express">Express</label>
        <input id="express" data-testid="express" type="checkbox" checked={express} onChange={(e) => setExpress(e.target.checked)} />
        <label htmlFor="zone">Zone</label>
        <input id="zone" data-testid="zone" type="number" min="1" max="3" value={zone} onChange={(e) => setZone(e.target.value)} required />
        <button type="submit" data-testid="calculate-quote">Calculate Quote</button>
        {quoteError && <p role="alert" data-testid="quote-error">{quoteError}</p>}
      </form>
      {quote && (
        <section aria-label="Quote Summary">
          <h2>Quote Summary</h2>
          <p>Discount: <span data-testid="discount-minor">{quote.discount_minor}</span></p>
          <p>Shipping: <span data-testid="shipping-minor">{quote.shipping_minor}</span></p>
          <p>Tax: <span data-testid="tax-minor">{quote.tax_minor}</span></p>
          <p>Total: <span data-testid="total-minor">{quote.total_minor}</span></p>
        </section>
      )}
    </main>
  );
}
