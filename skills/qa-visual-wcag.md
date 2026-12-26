---
name: qa-visual-wcag
category: qa
description: Computed style provenance, WCAG 2.2 contrast and target-size rules, and bounded PNG visual regression diffs.
---
# Visual Regression & WCAG Design Assurance

## Objective
Measure visual quality, layout integrity, and WCAG accessibility deterministically before attaching any optional advisory critique.

## Execution Checklist
1. **Deterministic Rules First:** Evaluate contrast ratios (`>= 4.5:1` normal text, `>= 3.0:1` large text), interactive hit targets (`>= 24x24 CSS px`), horizontal overflow, clipped text, and z-index occlusion from live computed layout boxes.
2. **Style Provenance Mapping:** Trace failing DOM nodes back to stylesheet selectors and component files so defect records include actionable `file_ref` and CSS token fixes.
3. **Bounded Pixel Diffs:** Decode PNG captures within strict dimension and byte budgets, mask dynamic regions/secrets prior to comparison, and fail closed if observation truncation prevents complete masking.
4. **Advisory Separation:** Keep measured rule violations immutable; treat LLM design commentary strictly as non-authoritative suggestions.
