---
name: qa-cdp-verification
category: qa
description: Direct CDP DOM/AX inspection, fresh locator resolution, and deterministic form replay without Playwright.
---
# Direct CDP Verification & Form Replay

## Objective
Verify web and WebView2 surfaces over QA Forge's owned direct Chrome DevTools Protocol (CDP) transport without external browser frameworks.

## Execution Checklist
1. **Confirm Target Identity:** Verify run nonce (`/__qa/health`) and origin allowlist (`127.0.0.1` approved fixture port) before attaching a CDP WebSocket session.
2. **Resolve Fresh Locators:** Re-query DOM + Accessibility (`Accessibility.getFullAXTree`) before every action. Prefer `data-testid` or exact `(role, accessible_name)` pairs; fail closed if a locator matches `0` or `>1` visible interactive nodes.
3. **Simulate Realistic Input:** Dispatch focus, bounded key events, and form state transitions with explicit per-step deadlines (`<= 15s`). Never synthesize `eval()` mutations to bypass disabled or obscured controls.
4. **Distinguish Empty vs Error States:** Assert semantic status banners so an empty search result is never conflated with a `5xx` or network failure, and verify retry recovery paths.
5. **Independent Postcondition:** Cross-check UI assertions against durable backend/SQLite or audit-log state before marking a scenario passed.
