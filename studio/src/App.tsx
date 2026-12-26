import React, { useEffect, useState } from 'react';
import { AgentReply, AgentTrace, type AgentResponse } from '@/components/AgentReply';
import { invokeIpc } from '@/lib/ipc';
import { ProviderModelFields } from '@/components/ProviderModelFields';

interface ApprovedTarget {
  id: string;
  label: string;
  kind: string;
  fixture_rel: string;
  replay_scenario_id: string | null;
  description: string;
}

interface ProviderPolicyStatus {
  provider: string;
  model: string;
  model_override: string | null;
  reasoning: string | null;
  allow_cloud: boolean;
  is_local: boolean;
  endpoint_host: string;
  key_configured: boolean;
  egress_allowed: boolean;
}

interface RunState {
  run_id: string;
  status: string;
  url: string;
  pid: number | null;
  cleanup_confirmed: boolean;
  error: string | null;
}

interface ReplayIntent {
  scenario_id: string;
  target_id: string;
  reason: string;
  token?: number;
}

interface CaseRecord {
  case_id: string;
  rule: string;
  run_id: string;
  build: string;
  transaction: string;
  variation: string;
  seeded: boolean;
  status: string;
  expected: unknown;
  actual: unknown;
  artifact: string;
}

interface StudioChatResponse extends AgentResponse {
  steps_taken: number;
  suggested_replay: ReplayIntent | null;
}

interface StepExecutionRecord {
  step_id: string;
  required: boolean;
  status: string;
  elapsed_ms: number;
  detail: string | null;
  artifacts: string[];
}

interface ScenarioRunReport {
  scenario_id: string;
  run_id: string;
  target_url: string;
  aggregate_status: string;
  zero_ai_calls: boolean;
  cleanup_confirmed: boolean;
  profile_removed: boolean;
  debug_port_closed: boolean;
  duration_ms: number;
  steps: StepExecutionRecord[];
}

interface StudioSnapshot {
  targets: ApprovedTarget[];
  provider: ProviderPolicyStatus;
  fixture_state: RunState | null;
  debug_cdp_bridge_enabled: boolean;
  cdp_port: number | null;
}

interface ProbeResult {
  project_name?: string;
  manifests_inspected?: { file: string; kind: string }[];
  candidate_components?: { id: string; kind: string }[];
}

interface PilotReport {
  release_verdict: string;
  platform_capabilities: { platform_id: string; support_status: string; known_limits: string }[];
  verdict_reason_codes: string[];
}

interface ChatItem {
  role: 'user' | 'assistant' | 'system';
  text: string;
  response?: AgentResponse;
}

export default function App({ initialTarget, draft, onDraftLoaded, onInvoice }: {
  initialTarget: string;
  draft?: { prompt: string };
  onDraftLoaded: () => void;
  onInvoice: () => void;
}) {
  const [snapshot, setSnapshot] = useState<StudioSnapshot | null>(null);
  const [selectedTarget, setSelectedTarget] = useState<string>(initialTarget);
  const [probeResult, setProbeResult] = useState<ProbeResult | null>(null);
  const [chatInput, setChatInput] = useState<string>('');
  useEffect(() => {
    if (!draft) return;
    setChatInput(draft.prompt);
    onDraftLoaded();
  }, [draft]);
  const [chatHistory, setChatHistory] = useState<ChatItem[]>([
    {
      role: 'system',
      text: 'Ask about the selected test target or prepare WEB-FORM-001.',
    },
  ]);
  const [pendingReplay, setPendingReplay] = useState<ReplayIntent | null>(null);
  const [brokenMode, setBrokenMode] = useState<string>('');
  const [replayReport, setReplayReport] = useState<ScenarioRunReport | null>(null);
  const [replayPreview, setReplayPreview] = useState<string | null>(null);
  const [liveSteps, setLiveSteps] = useState<StepExecutionRecord[]>([]);
  const [evidence, setEvidence] = useState<PilotReport | null>(null);
  const [workflowRecords, setWorkflowRecords] = useState<CaseRecord[]>([]);

  const [providerKind, setProviderKind] = useState<string>('agy_acp');
  const [providerModel, setProviderModel] = useState<string>('');
  const [providerReasoning, setProviderReasoning] = useState('');
  const [allowCloud, setAllowCloud] = useState<boolean>(false);

  const [busy, setBusy] = useState<string | null>(null);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);

  useEffect(() => {
    if (busy !== 'Running WEB-FORM-001...') return;
    let active = true;
    let pending = false;
    const timer = window.setInterval(async () => {
      if (pending) return;
      pending = true;
      try {
        const steps = await invokeIpc<StepExecutionRecord[]>('ipc_replay_progress');
        if (active) setLiveSteps(steps);
      } catch {
        // The final replay response carries the authoritative verdict and any error.
      } finally {
        pending = false;
      }
    }, 200);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [busy]);

  async function refreshAll() {
    try {
      const snap = await invokeIpc<StudioSnapshot>('ipc_get_snapshot');
      setSnapshot(snap);
      setProviderKind(snap.provider.provider);
      setProviderModel(snap.provider.model_override ?? '');
      setProviderReasoning(snap.provider.reasoning ?? '');
      setAllowCloud(snap.provider.allow_cloud);
    } catch (err) {
      setErrorBanner(String(err));
    }
    try {
      const rep = await invokeIpc<PilotReport>('ipc_load_evidence');
      setEvidence(rep);
    } catch {
      // Evidence may be absent before first run; keep UI clean.
    }
  }

  useEffect(() => {
    void refreshAll();
  }, []);

  async function handleProbeTarget() {
    setBusy('Inspecting target...');
    setErrorBanner(null);
    try {
      const res = await invokeIpc<ProbeResult>('ipc_probe_target', {
        targetId: selectedTarget,
      });
      setProbeResult(res);
    } catch (err) {
      setErrorBanner(String(err));
    } finally {
      setBusy(null);
    }
  }

  async function handleStartFixture() {
    setBusy('Starting fixture...');
    setErrorBanner(null);
    try {
      const st = await invokeIpc<RunState>('ipc_start_fixture');
      setSnapshot((prev) => (prev ? { ...prev, fixture_state: st } : prev));
    } catch (err) {
      setErrorBanner(String(err));
    } finally {
      setBusy(null);
    }
  }

  async function handleStopFixture() {
    setBusy('Stopping fixture...');
    setErrorBanner(null);
    try {
      const st = await invokeIpc<RunState | null>('ipc_stop_fixture');
      setSnapshot((prev) => (prev ? { ...prev, fixture_state: st } : prev));
    } catch (err) {
      setErrorBanner(String(err));
    } finally {
      setBusy(null);
    }
  }

  async function handleSendChat(e: React.FormEvent) {
    e.preventDefault();
    const msg = chatInput.trim();
    if (!msg) return;
    setChatInput('');
    setErrorBanner(null);
    setChatHistory((prev) => [...prev, { role: 'user', text: msg }]);
    setBusy('Reading your message...');
    try {
      const command = msg.toLowerCase().replace(/[?.!]$/, '');
      const cases: Record<string, string> = {
        'test login identity': 'D02', 'test search errors': 'D03', 'test order persistence': 'D01',
      };
      if (cases[command]) {
        await prepare(cases[command], '');
        return;
      }
      if (command === 'show me the evidence' && workflowRecords.length) {
        const summary = workflowRecords.map(record => `${record.case_id} · ${record.rule} · build ${record.build.slice(0, 12)} · run ${record.run_id}\n${record.artifact}`).join('\n');
        setChatHistory(previous => [...previous, { role: 'assistant', text: summary }]);
        return;
      }
      const res = await invokeIpc<StudioChatResponse>('ipc_chat_turn', {
        message: msg,
        targetId: selectedTarget,
      });
      setChatHistory((prev) => [
        ...prev,
        { role: 'assistant', text: res.reply, response: res },
      ]);
      if (!res.failure && res.suggested_replay) {
        await prepare(res.suggested_replay.scenario_id, brokenMode);
      }
    } catch (err) {
      setErrorBanner(String(err));
      setChatHistory((prev) => [
        ...prev,
        { role: 'system', text: `Could not run request: ${String(err)}` },
      ]);
    } finally {
      setBusy(null);
    }
  }

  async function prepare(operation: string, mode: string) {
    setErrorBanner(null);
    const ticket = await invokeIpc<{token: number; target: string; build: string}>('ipc_prepare_workflow', {
      operation, mode: mode || null,
    });
    setPendingReplay({
      scenario_id: operation, target_id: ticket.target, token: ticket.token,
      reason: `Confirm ${operation} on ${ticket.target}, build ${ticket.build.slice(0, 12)}.`,
    });
  }

  async function handlePrepareReplay() {
    if (selectedTarget !== 'web-fixture') return;
    setBusy('Preparing web replay');
    try { await prepare('WEB-FORM-001', brokenMode); }
    catch (reason) { setErrorBanner(String(reason)); }
    finally { setBusy(null); }
  }

  async function changeTarget(targetId: string) {
    setBusy('Updating target');
    try {
      await invokeIpc('ipc_conversation_scope', { target: targetId, mode: 'good' });
      setSelectedTarget(targetId);
      setPendingReplay(null);
      setWorkflowRecords([]);
    } catch (reason) { setErrorBanner(String(reason)); }
    finally { setBusy(null); }
  }

  async function changeBrokenMode(mode: string) {
    setBrokenMode(mode);
    setPendingReplay(null);
    setBusy('Refreshing replay confirmation');
    try { await prepare('WEB-FORM-001', mode); }
    catch (reason) { setErrorBanner(String(reason)); }
    finally { setBusy(null); }
  }

  async function handleConfirmReplay() {
    if (selectedTarget !== pendingReplay?.target_id || !pendingReplay.token) return;
    if (pendingReplay.scenario_id !== 'WEB-FORM-001') {
      const token = pendingReplay.token;
      setPendingReplay(null);
      setBusy('Running registered workflow');
      try {
        const records = await invokeIpc<CaseRecord[]>('ipc_confirm_workflow', { token });
        setWorkflowRecords(records);
        const summarize = (r: CaseRecord) => {
          const actual = r.actual && typeof r.actual === 'object' && 'independent' in r.actual ? r.actual.independent : r.actual;
          return `${r.variation} · ${r.status}${r.seeded ? ' (deliberate fault)' : ''}\n${r.rule} · run ${r.run_id}\nExpected ${JSON.stringify(r.expected)}\nActual ${JSON.stringify(actual)}`;
        };
        setChatHistory(previous => [...previous, { role: 'assistant', text: records.map(summarize).join('\n\n') }]);
      } catch (reason) { setErrorBanner(String(reason)); }
      finally { setBusy(null); }
      return;
    }
    setBusy('Running WEB-FORM-001...');
    setErrorBanner(null);
    setReplayReport(null);
    setReplayPreview(null);
    setLiveSteps([]);
    try {
      const report = await invokeIpc<ScenarioRunReport>('ipc_run_web_replay', {
        token: pendingReplay.token,
      });
      setReplayReport(report);
      setPendingReplay(null);
      setReplayPreview(await invokeIpc<string | null>('ipc_replay_preview'));
      await refreshAll();
    } catch (err) {
      setErrorBanner(String(err));
    } finally {
      setBusy(null);
    }
  }

  async function handleApplyProvider(e: React.FormEvent) {
    e.preventDefault();
    setBusy('Updating provider policy...');
    setErrorBanner(null);
    try {
      const status = await invokeIpc<ProviderPolicyStatus>('ipc_set_provider_policy', {
        provider: providerKind,
        model: providerModel.trim() || null,
        reasoning: providerReasoning || null,
        allowCloud,
      });
      setSnapshot((prev) => (prev ? { ...prev, provider: status } : prev));
    } catch (err) {
      setErrorBanner(String(err));
    } finally {
      setBusy(null);
    }
  }

  const currentTarget =
    snapshot?.targets.find((t) => t.id === selectedTarget) ?? null;
  const fixtureStatus = snapshot?.fixture_state?.status ?? 'stopped';

  return (
    <div className="studio-shell" data-testid="studio-app-ready">
      <header className="studio-header">
        <div className="brand-block">
          <h1>Fixture chat</h1>
        </div>

        <div className="toolbar-controls">
          <button type="button" disabled={busy !== null} onClick={onInvoice}>Back to invoice</button>
          <label className="inline-label">
            Target
            <select
              data-testid="target-picker"
              value={selectedTarget}
              disabled={busy !== null}
              onChange={(e) => void changeTarget(e.target.value)}
            >
              {(snapshot?.targets ?? [
                { id: 'web-fixture', label: 'Web Fixture (127.0.0.1:4173)' },
                { id: 'tauri-fixture', label: 'Tauri Desktop Fixture' },
                { id: 'winforms-fixture', label: 'WinForms Desktop Fixture' },
                { id: 'wpf-fixture', label: 'WPF Desktop Fixture' },
              ]).map((t) => (
                <option key={t.id} value={t.id}>
                  {t.label}
                </option>
              ))}
            </select>
          </label>
          <button
            type="button"
            data-testid="probe-target-btn"
            onClick={handleProbeTarget}
            disabled={busy !== null}
          >
            Inspect target
          </button>

          <span className="pill" data-testid="fixture-status-pill">
            Fixture: {fixtureStatus}
          </span>
          <button
            type="button"
            data-testid="start-fixture-btn"
            onClick={handleStartFixture}
            disabled={busy !== null || fixtureStatus === 'ready' || fixtureStatus === 'starting'}
          >
            Start fixture
          </button>
          <button
            type="button"
            data-testid="stop-fixture-btn"
            onClick={handleStopFixture}
            disabled={busy !== null || !snapshot?.fixture_state}
          >
            Stop fixture
          </button>
        </div>
      </header>

      {errorBanner && (
        <div className="error-banner" data-testid="studio-error-banner" role="alert">
          {errorBanner}
        </div>
      )}
      {busy && (
        <div className="busy-banner" data-testid="studio-busy-banner">
          {busy}
        </div>
      )}

      <div className="studio-grid">
        <section className="panel chat-column" data-testid="chat-panel">
          <div className="panel-header">
            <h2>QA Chat</h2>
            <button
              type="button"
              className="secondary-btn"
              data-testid="prepare-replay-btn"
              onClick={handlePrepareReplay}
              disabled={busy !== null || selectedTarget !== 'web-fixture'}
            >
              Prepare WEB-FORM-001
            </button>
          </div>

          {currentTarget && (
            <p className="muted-note">
              Scope: <code>{currentTarget.fixture_rel}</code> — {currentTarget.description}
            </p>
          )}

          {pendingReplay && (
            <div className="confirm-card" data-testid="replay-confirm-card">
              <strong>Confirm test {pendingReplay.scenario_id}</strong>
              <p>{pendingReplay.reason}</p>
              <div className="confirm-actions">
                {pendingReplay.scenario_id === 'WEB-FORM-001' && <label>
                  Fault mode:
                  <select
                    data-testid="replay-broken-mode"
                    value={brokenMode}
                    onChange={(e) => void changeBrokenMode(e.target.value)}
                  >
                    <option value="">Clean baseline</option>
                    <option value="wrong_identity">wrong_identity</option>
                    <option value="broken_search">broken_search</option>
                    <option value="slow_search">slow_search</option>
                  </select>
                </label>}
                <button
                  type="button"
                  data-testid="confirm-replay-btn"
                  onClick={handleConfirmReplay}
                  disabled={busy !== null}
                >
                  Confirm &amp; Run Replay
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  data-testid="cancel-replay-btn"
                  onClick={() => {
                    setPendingReplay(null);
                    void invokeIpc('ipc_invoice_cancel').catch(reason => setErrorBanner(String(reason)));
                  }}
                  disabled={busy !== null}
                >
                  Cancel
                </button>
              </div>
            </div>
          )}

          <div className="chat-log" data-testid="chat-messages">
            {chatHistory.map((item, idx) => (
              <div key={idx} className={`chat-msg chat-${item.role}`}>
                <div className="chat-role">{item.role}</div>
                {item.response ? <>
                  <AgentReply response={item.response} />
                  <AgentTrace entries={item.response.tool_trace} />
                </> : <div className="chat-text">{item.text}</div>}
              </div>
            ))}
          </div>

          <form className="chat-form" onSubmit={handleSendChat}>
            <input
              type="text"
              data-testid="chat-input"
              value={chatInput}
              onChange={(e) => setChatInput(e.target.value)}
              placeholder="Ask about an approved synthetic target or request WEB-FORM-001 replay..."
              maxLength={4096}
            />
            <button type="submit" data-testid="chat-send-btn" disabled={busy !== null}>
              Send
            </button>
          </form>
        </section>

        <section className="panel timeline-column" data-testid="run-timeline">
          <div className="panel-header">
            <h2>Current Run Timeline</h2>
          </div>

          {!replayReport && liveSteps.length > 0 && (
            <ol className="step-list" data-testid="live-replay-steps">
              {liveSteps.map((s) => (
                <li key={s.step_id} className="step-item">
                  <span className="step-id">{s.step_id}</span>
                  <span className={`step-status status-${s.status}`}>{s.status}</span>
                  <span className="step-ms">{s.elapsed_ms} ms</span>
                </li>
              ))}
            </ol>
          )}
          {replayReport ? (
            <div className="verdict-card" data-testid="replay-verdict">
              <div className="verdict-row">
                <strong>{replayReport.scenario_id}</strong>
                <span className={`verdict-pill status-${replayReport.aggregate_status}`}>
                  {replayReport.aggregate_status}
                </span>
              </div>
              <div className="verdict-meta">
                run_id: <code>{replayReport.run_id}</code> | duration:{' '}
                {replayReport.duration_ms} ms | zero_ai:{' '}
                {String(replayReport.zero_ai_calls)} | cleanup:{' '}
                {String(replayReport.cleanup_confirmed)} | profile_removed:{' '}
                {String(replayReport.profile_removed)} | port_closed:{' '}
                {String(replayReport.debug_port_closed)}
              </div>
              <ol className="step-list">
                {replayReport.steps.map((s) => (
                  <li key={s.step_id} className="step-item">
                    <span className="step-id">{s.step_id}</span>
                    <span className={`step-status status-${s.status}`}>{s.status}</span>
                    <span className="step-ms">{s.elapsed_ms} ms</span>
                    {s.detail && <div className="step-detail">{s.detail}</div>}
                  </li>
                ))}
              </ol>
            </div>
          ) : (
            <p className="muted-note">
              No replay run yet. Confirm WEB-FORM-001 to view independent step verdicts.
            </p>
          )}

          {probeResult && (
            <div className="probe-card" data-testid="probe-summary">
              <strong>Probe Result</strong>
              <div>Manifests: {probeResult.manifests_inspected?.length ?? 0}</div>
              <div>Components: {probeResult.candidate_components?.length ?? 0}</div>
            </div>
          )}
        </section>

        <details className="side-column">
          <summary>Tools and provider settings</summary>
          <section className="panel" data-testid="evidence-list">
            <div className="panel-header">
              <h2>Evidence List</h2>
              <button
                type="button"
                className="secondary-btn"
                data-testid="refresh-evidence-btn"
                onClick={refreshAll}
                disabled={busy !== null}
              >
                Refresh
              </button>
            </div>
            {evidence ? (
              <div>
                <div className="muted-note">
                  Historical pilot verdict: <strong>{evidence.release_verdict}</strong>
                </div>
                <p className="muted-note">{evidence.verdict_reason_codes.join(', ')}</p>
                <ul className="evidence-items">
                  {evidence.platform_capabilities.map((item) => (
                    <li key={item.platform_id}>
                      <strong>{item.platform_id}</strong> ({item.support_status}) {item.known_limits}
                    </li>
                  ))}
                </ul>
              </div>
            ) : (
              <p className="muted-note">No saved evidence in .qa-data.</p>
            )}
            {replayPreview && <img className="replay-preview" data-testid="replay-preview" src={replayPreview} alt="Redacted annotated web replay screenshot" />}
          </section>

          <section className="panel" data-testid="provider-settings">
            <div className="panel-header">
              <h2>Provider Policy</h2>
            </div>
            <form className="policy-form" onSubmit={handleApplyProvider}>
              <label>
                Provider
                <select
                  data-testid="provider-select"
                  value={providerKind}
                  onChange={(e) => { setProviderKind(e.target.value); setProviderModel(''); setProviderReasoning(''); }}
                >
                  <optgroup label="ACP">
                    <option value="agy_acp">Antigravity (agy acp, default)</option>
                    <option value="codex_acp">Codex (ACP)</option>
                    <option value="gemini_acp">Gemini CLI (ACP)</option>
                    <option value="acp">Compatible agents (ACP stdio)</option>
                  </optgroup>
                  <optgroup label="Direct API">
                    <option value="openai">GPT (openai)</option>
                    <option value="gemini">Gemini (gemini)</option>
                    <option value="anthropic">Claude (anthropic)</option>
                    <option value="opencode">OpenCode</option>
                    <option value="opencode_go">OpenCode Go</option>
                    <option value="nvidia">NVIDIA NIM (nvidia)</option>
                  </optgroup>
                </select>
              </label>

              <ProviderModelFields
                id="provider-policy"
                provider={providerKind}
                model={providerModel}
                reasoning={providerReasoning}
                onModelChange={setProviderModel}
                onReasoningChange={setProviderReasoning}
              />

              <label className="checkbox-row">
                <input
                  type="checkbox"
                  data-testid="allow-cloud-toggle"
                  checked={allowCloud}
                  onChange={(e) => setAllowCloud(e.target.checked)}
                />
                Allow cloud egress (requires env API key)
              </label>

              <button type="submit" data-testid="apply-provider-btn" disabled={busy !== null}>
                Apply Policy
              </button>
            </form>

            {snapshot && (
              <div className="policy-status" data-testid="provider-status">
                <div>Active: {snapshot.provider.provider} / {snapshot.provider.model}</div>
                <div>Endpoint: {snapshot.provider.endpoint_host}</div>
                <div>Key configured (Rust env): {String(snapshot.provider.key_configured)}</div>
                <div>Egress allowed: {String(snapshot.provider.egress_allowed)}</div>
              </div>
            )}
          </section>
        </details>
      </div>
    </div>
  );
}
