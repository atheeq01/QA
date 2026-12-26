---
name: sec-localhost-probes
category: security
description: Inspect response headers and review configuration for an owned loopback fixture.
---
# Loopback HTTP Security Headers

## Objective
Review the HTTP security configuration of the owned synthetic fixture.

## Execution Checklist
1. Verify the service is the owned QA Forge fixture.
2. Use the QA Lab security header audit to inspect the ordinary root response for Content Security Policy, content type protection, and frame restrictions.
3. Read the reviewed application configuration for allowed origins and credential handling.
4. Record the observed headers and configuration references. Mark any unsupported check as unverified.
