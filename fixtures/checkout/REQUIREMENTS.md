# Checkout Pricing Specification

Independent functional specification for the synthetic checkout pricing engine (`price(&Cart, Option<Mutation>) -> Result<Quote, String>`). All monetary values are integer minor units (e.g., cents) using `i64`. Fractional minor units in percentage calculations are truncated toward zero (`(amount * pct) / 100`).

## Inputs & Validation (`Cart`)

All fields use `snake_case` serialization:
- `subtotal_minor: i64` — must be in `1..=10_000_000`.
- `quantity: u32` — must be in `1..=1_000`.
- `member: bool` — loyalty membership flag.
- `coupon: bool` — promotional coupon flag.
- `express: bool` — expedited shipping flag.
- `zone: u8` — shipping/tax zone, must be `1` (domestic), `2` (regional), or `3` (remote).

Any out-of-range input returns `Err(String)`.

## Business Rules (`Quote`)

1. **Discount (`discount_minor`)**
   - Sum applicable percentage bonuses:
     - Bulk quantity: `+5%` if `quantity >= 10`; otherwise `+2%` if `quantity >= 5`.
     - Membership: `+5%` if `member == true`.
     - Coupon: `+10%` if `coupon == true` and `subtotal_minor >= 2_000`.
   - Cap the combined discount rate at `15%`.
   - `discount_minor = (subtotal_minor * capped_rate) / 100`.
   - `discounted_subtotal = subtotal_minor - discount_minor`.

2. **Shipping (`shipping_minor`)**
   - Free standard shipping (`0`) applies when all three hold: `discounted_subtotal >= 10_000`, `express == false`, and `zone != 3`.
   - Otherwise, `shipping_minor = base_shipping + express_surcharge`:
     - `base_shipping`: Zone 1 = `500`, Zone 2 = `1_200`, Zone 3 = `2_500`.
     - `express_surcharge`: `1_000` if `express == true`, else `0`.

3. **Tax (`tax_minor`)**
   - Tax is applied to `discounted_subtotal + shipping_minor`.
   - Zone tax rates: Zone 1 = `8%`, Zone 2 = `10%`, Zone 3 = `12%`.
   - `tax_minor = ((discounted_subtotal + shipping_minor) * tax_rate) / 100`.

4. **Total (`total_minor`)**
   - `total_minor = discounted_subtotal + shipping_minor + tax_minor`.

## Concrete Expected Quotes

| Case | Input `Cart` (`subtotal, qty, member, coupon, express, zone`) | Expected `Quote` (`discount, shipping, tax, total`) |
| --- | --- | --- |
| Baseline domestic | `(1000, 1, false, false, false, 1)` | `(0, 500, 120, 1620)` |
| Capped 15% + free shipping | `(12000, 10, true, true, false, 1)` | `(1800, 0, 816, 11016)` |
| Express + Zone 2 + small bulk | `(2000, 5, false, true, true, 2)` | `(240, 2200, 396, 4356)` |
| Zone 3 high-value (no free ship) | `(20000, 1, false, false, false, 3)` | `(0, 2500, 2700, 25200)` |
| Truncation check | `(105, 5, false, false, false, 1)` | `(2, 500, 48, 651)` |

## Distinguishing Boundary Inputs

- **Discounted vs. raw subtotal for free shipping**: `(10000, 1, true, false, false, 1)` -> `discounted_subtotal = 9500 < 10000`, so shipping is `500`, tax `800`, total `10800` (not free shipping).
- **Exact free shipping boundary**: `(10000, 1, false, false, false, 1)` -> `discounted_subtotal = 10000`, shipping `0`, tax `800`, total `10800`.
- **Coupon minimum boundary**: `(1999, 1, false, true, false, 1)` -> `discount_minor = 0`; `(2000, 1, false, true, false, 1)` -> `discount_minor = 200`.
- **Express blocks free shipping**: `(10000, 1, false, false, true, 1)` -> shipping `1500`, tax `920`, total `12420`.
- **Discount cap saturation**: `(2000, 10, true, true, false, 1)` -> raw rate `20%` capped to `15%` (`discount_minor = 300`, not `400`).
