# QA Forge Studio user guide

## 1. What QA Forge does and why to use it

QA Forge Studio is a desktop app for reviewing software changes before release. It brings together the change a developer made, the behavior a business owner expects, and the evidence a tester needs to explain a result.

**The big picture**  
Open a project → compare two saved versions → find relevant requirements → draft checks → run supported checks → share the findings.

- **Testers** can narrow a review to the areas affected by a change, find existing tests, and draft missing ones.
- **Business analysts and product owners** can confirm that the expected behavior comes from the right report or user story and resolve gaps before testing.
- **Developers** can see which files, functions, or button declarations changed and use the evidence to investigate a defect.
- **Release reviewers** can see the exact version reviewed, which checks ran, and what still needs an answer.

For example, a developer changes when a checkout discount applies. QA Forge can point to the changed code, find the pricing rule in your imported report, and suggest testing just below, exactly at, and just above the threshold. If the review can run the approved checkout package, it supplies observed results as well. Your team decides whether the available evidence is enough for release.

## 2. Start the app and open a project

1. Use the [launcher for your operating system](../README.md#quick-start) to open **QA Forge Studio**. Windows desktop testing, native approvals and Windows credential storage require a Windows host.
2. Choose **Open Folder** for a trusted project or **Import repository** for a public GitHub or Azure DevOps URL. Git history is optional for startup checks.
3. In **Chat**, choose **Start and check this project** and press **Send**. See **Tests** for the results and **Files** for the source structure.
4. To add optional requirements, expand **Report knowledge**. Select one or more PDF or UTF-8 text files, choose **BA report**, **User stories**, **Test report**, or **Other document** for each file, and select **Import**. Export Word documents to Markdown or text first. Review the result for each file, including PDF pages flagged as scanned or unreadable.

Under **Documents**, choose **Edit** to rename a document or change its type. Choose **Replace file** to upload a new version of an imported document. Choose **Delete** to remove the document and its version history from the workspace index. Studio keeps the original files on disk.
To try the built-in samples, open **Test Runs → Examples**.

Use **Files** to check which project is open. The **Index BA and story drafts** button adds drafts generated from source to the search library. Review them with the business owner before relying on them as requirements. Include acceptance criteria, issue references, and worked examples in the text you import when available.

## 3. Review a change from start to finish

1. Pick the **base**, the version you want to compare against, and the **candidate**, the version under review. Each saved version has a unique Git commit ID. Confirm both IDs in the result so the review can be reproduced even when a branch moves.
2. Ask **Review candidate commit from main to feature/checkout** in **Chat**, replacing the example branch names. The review starts with changed files, functions, and the commit message. Its **blast radius** is a list of related areas that may also need testing.
3. Read the requirement citations. Open the cited file and lines to confirm the rule. Record missing criteria, conflicting reports, and issue details your team still needs to supply. A matching search result can help you locate the rule.
4. Review the draft cases and expected outcomes. Decide which quick **smoke checks** should confirm essential flows and which **business checks** should exercise rules such as pricing and eligibility. Small, focused checks of individual rules are often called unit checks.
5. Ask **Test candidate commit from main to feature/checkout** to request execution. The built-in candidate runner supports the approved synthetic checkout package, a test shop with made-up data. For a different project, use your team's approved test process when QA Forge cannot verify the candidate.
6. Select **Copy QA report path**. Open `QA.md` for the readable report. The same folder contains `test-cases.json` and `report-citations.json`. Share the candidate ID, results, and follow-up work in your team's review or issue tracker.

## 4. Find your way around Chat

- **Chat** is the main workspace for asking about your project, searching reports, comparing revisions, and producing the commit QA report. To check buttons, ask **Which buttons changed from main to feature/checkout?** This checks declarations in supported React source files. Confirm appearance and click behavior in a live test.
- **Tests** lists recorded runs, generated cases, and existing tests found in the project. Open a run to inspect available screenshots, network activity, or logs. Use the log scanner to analyze project logs or pasted test output.
- **Files** shows the folder structure and business-analysis draft. Use **Run checks and create BA report** for the project review, or **Import from GitHub or Azure DevOps** when you have access to a supported repository. A runtime profile records details such as the app type and test URL.
- **Test Runs → Examples** opens guided sample targets, including invoice and web-form examples. Use them to learn the workflow with built-in test data.
- **Test Runs → Specialists** offers focused guidance with shortcuts such as **Compare functions** and **Review code boundaries**. Open **Run details** to see available tool activity. For a commit in your own project, start in **Chat**.

Ask **Explain the last two Git changes** for a short comparison. Expand **Git evidence** to see the commit IDs and available source references. You can ask **What is affected by those changes?** to continue with the same revisions.

After a successful Git comparison in Chat, ask **What changed since the previous review?** Studio uses the last compared commit for that workspace and compares it with the currently selected head. Confirm the two IDs in the answer.

## 5. Find the right sidebar tab

- **Overview** gives you a starting dashboard, shortcuts, and a quick prompt. Use it to choose where to work.
- **Test Runs** (formerly QA Lab) explains project checks and gives access to built-in demo tools. Use it to explore browser pages, accessibility and appearance, Windows controls, or sample service and data checks.
- **Bugs** (formerly Defects) records expected and actual behavior, severity, and source references. Update the issue status, export a bug sheet, or open **Import from Jira** as a secondary action. If a connector is configured, review the notification preview before confirming a send.
- **Git Changes** (formerly GitOps Diff) compares two branches or commits and shows their history, individual changes, and possible impact. Choose this when you need to inspect the evidence behind a summary.
- **Code Quality** scans a selected source target for indicators such as complexity or duplication. Use findings to decide what deserves a closer review.
- **Repositories** (under **Advanced**, formerly Repo Library) saves a searchable snapshot of a selected branch. Scan the branch, choose its snapshot, and ask a code question or compare it with another branch.
- **Agents & Tools** (under **Advanced**, formerly Agents & MCP) lists specialist roles, reusable instructions called skills, and available tool definitions. Project reviews can run inside Studio. MCP is a way for compatible external tools to connect.
- **Rules & Automation** (under **Advanced**, formerly Rules & Schedules) separates **Business Rules** and **Scheduled Tests** for the built-in demo workspaces, exports QA and coverage reports, and records check intervals. Use **Run if due** to check a saved schedule on request.
- **Settings** groups options into **General**, **AI Provider**, **Data & Privacy**, **Integrations**, and **Advanced** (Report Search & Storage). For a local review, start with keyword search.

In **Report Search & Embeddings**, Local keyword search keeps ordinary report searches on the device. To use Gemini, save an embedding API key and select **Test connection**. Studio uses the dedicated key when configured and otherwise reads the existing Gemini key. Enable **Allow prompts to cloud providers** in **Data & Privacy**, then select Gemini and the semantic or hybrid strategy. An uncached query may then go to the embedding provider.

For an approved synthetic report, select the Gemini checkbox when importing or re-importing the file to generate vectors. If Gemini indexing fails on a first import or on the current version, the file stays available for keyword search. Correct the displayed error and select **Resume indexing** to retry. Documented test case and requirement lookups can use the local catalog directly. Follow-up questions about a citation reopen the original evidence.

### Checking business outcomes

For a successful submission, configure an assertion on the actual JSON value, for example `"accepted":true`. For a rejection, specify the expected error and a read-only check for the state that must stay unchanged. A matching HTTP status alone cannot establish the reason.

When asking to submit for a named person as a specific role, configure one mutation and a read-only SQLite query that returns no matching row before it and one matching row afterward. Alias the result columns as `transaction_id`, `identity`, and `role`. The transaction ID must match the receipt. For a quota change, select the numeric balance first and the role alongside it, and configure the expected final balance. Without sufficient evidence, treat the outcome as inconclusive.

For offline defect retests, repeat the original assertion with the same ID, kind and expected value. A passing step with no checks or only an unrelated health check leaves the defect unverified.

To recompute the verdict of a saved universal runtime check without sending any requests, run `ui_automation workspace replay-verdict <path-to-mcp-evidence.json>`. The CLI exits successfully for a passed verdict. An incomplete HTTP response yields an unverifiable check. A complete response with a wrong value fails its assertion.

To use **OpenCode**, open **Settings → AI Provider**, select **OpenCode**, paste your key in the masked field, and click **Save API key**. Studio stores it in the local `.env` as `OPENCODE_API_KEY`. Click **Load available models**, select a model, and save the provider. For ordinary model chat, open **Settings → Data & Privacy**, enable cloud prompts, and select **Conversation and history**. Adaptive browser planning also requires **New QA requests** and **Browser observations**. Enable **Git diff evidence** and **Database evidence** individually when approved for cloud use. [OpenCode inference documentation](https://opencode.ai/docs/console/api/inference/)

**Chat** restores the selected chat for each project from the local SQLite catalog. Use the **Conversations** sidebar to search, switch sessions, or start a **New chat**. Each chat’s three-dot menu offers **Rename chat**, **Pin chat**, and **Delete chat**. Deletion requires confirmation and removes the chat and its local conversation context. Shared QA evidence stays available.

Open **Settings → Advanced → Storage & Cache** to clear rebuildable indexes for the selected project. Clearing the cache requires a separate confirmation.

Ask **How can I fix it?**, **Explain this to the developer**, or **Which API is slow?** after a QA run to use its recorded assertions, source, or timings locally. **Retest it** restores the earlier request for review and requires you to send it. Set `QA_CONVERSATION_LOCAL_MODEL` and `QA_LOCAL_API_BASE` in `.env` to use a trusted loopback model when cloud conversation access is denied.

For a Go subscription, select **OpenCode Go** and use a key from your Go workspace. Type a model ID such as `beam-contributor` directly in **Model**, or use the Go catalog. A manual entry still follows OpenCode's account, model, and privacy rules. [OpenCode Go](https://opencode.ai/docs/console/go/)

## 6. How the app produces a result

### Main agent and specialist roles

```mermaid
flowchart TD
    Request["Your question in Specialists"] --> Main["Main agent chooses relevant roles"]
    Main --> QA["QA · Suggest checks"]
    Main --> Review["Code review · Spot risks"]
    Main --> Report["Reporting · Summarize findings"]
    QA --> Reply["One reply in Studio"]
    Review --> Reply
    Report --> Reply
```

The specialists are sub-agent roles that guide one reply. Choose **Chat → Specialists** for advice. Use **Chat** for a project review or to request supported test execution.

**Project evidence.** Studio reads the two selected Git versions and maps known connections between source files, code, and business rules. That local map is called a knowledge graph. It helps the app identify likely follow-up areas. A connection in the map is a reason to check behavior.

**Business evidence.** The project report library saves versions of imported documents locally and returns passages with their source and line numbers. Built-in keyword search works without an AI provider. For authorized synthetic reports, optional Gemini search can match meaning using a numerical index. It uses a Gemini API key, and the workspace can reuse saved search data when you switch chat providers.

**Assistance.** AI can help explain a finding or suggest cases. In **Settings**, an ACP option such as Codex connects through an installed, authenticated agent adapter. A direct API option uses the selected cloud provider's key. Report search has its own setting. Keep confidential reports on local keyword search unless your team has authorized sending them.

**Test evidence.** A supported run checks that the test package matches the candidate before executing. The checkout example evaluates pricing, smoke flows, and observed browser, service, and saved receipt results against a separately defined expectation.

### Run adaptive browser QA

Open a trusted local web project, describe the flow and the outcomes that should be visible, then choose **Run browser QA**. The agent uses the project's discovered entry point. For an already running test frontend, open **Run options** and enter its exact loopback URL. A running target discovered by port also needs a configured readiness identity.

Use an ACP or cloud provider with permission for QA prompts and runtime observations. Enable screenshot sharing only for eligible test pages if you want the provider to read text from screenshots. The driver checks the region against the current image and DOM before clicking. Studio's browser QA mode blocks credential entry and native form submission.

The report links to the action trace and verified outcomes. If the agent cannot establish an outcome, it reports **Unable to verify**. The defaults are 16 action turns and four unverified attempts. Set the QA_WEB_AGENT_TURNS and QA_WEB_AGENT_RETRIES environment variables before launching Studio to change those limits.

### Run repository tests from chat

Open **Discovered** in the test catalog and choose **Run in chat**. Send the prepared request to run the selected case. QA Forge checks the ID and title against the current catalog. You can also send `run all repository tests`, `run Python tests`, `run dotnet tests`, `run JS tests`, `run TS tests`, `run Rust tests` or `run Go tests`.

These runs use the local Codex Windows sandbox and Python launcher. Prepare the test dependencies locally. Cargo uses locked offline resolution, .NET uses existing restored packages, and JavaScript uses Node's test runner or a local Jest or Vitest installation. Standalone Python and Node scripts need TAP output. Suite requests group Cargo and .NET cases by project. Discovery covers six directory levels and up to 300 entries. The report identifies truncated coverage, missing runners and zero-test runs.

For a local stdio MCP server, set its launch command in the project runtime profile and send `test MCP server`. To verify that a tool is advertised, send `check MCP tool echo` or `check MCP tool fixture/echo` when selecting a named server. QA Forge checks initialization and a bounded tool listing without invoking the tool. Tool behavior requires its own test cases.

For SQLite, set the workspace-relative database file in the runtime profile. Send `check SQLite table inventory` or `check SQLite column inventory.available` to verify the schema. These checks open the database read-only and inspect schema metadata without reading table rows.

## 7. Read the result and hand it off

- **Verified synthetic candidate** means the packaged checks passed for the exact test candidate. State which flows the evidence covers.
- **Failed synthetic candidate** means the package ran and its required evidence did not satisfy verification. Open the observed results, find the expected behavior, and create a defect with the two side by side.
- **Unable to verify** means the report lacks the evidence needed for a verdict. It can also appear after a review-only request. Read the execution section for the reason and record who will obtain the missing evidence.
- **Draft or discovered test** means there is a proposed case or a test definition to inspect. Look in **Executed runs & evidence** or the commit report for an execution result.

A handoff can fit in one paragraph. *Reviewed `main` against candidate `abc1234`. The report cites the checkout discount rule in the BA file. Draft cases cover below, at, and above the threshold. Verification is pending until QA runs those cases against the candidate and attaches the outputs.*

If a comparison fails, check the open folder and confirm the two branch names or commit IDs exist in that local project. If report search is empty, confirm you imported the report into this workspace and try an exact phrase. For installation or provider issues, see the [Studio setup and troubleshooting guide](../studio/README.md).

## Desktop QA with disposable data

QA Forge recognizes Tkinter entry points as Python desktop projects. For the bundled synthetic check on Windows, open `fixtures/python-tk` and ask **Verify Tk quote**. Set `QA_FORGE_TK_PYTHON_EXE` to an approved local `python.exe` and `QA_FORGE_TK_PYTHON_SHA256` to its SHA-256 before starting Studio. The check launches its bundled fixture, verifies the process and window identity, and checks the displayed total after one input. Other Tk applications are identified for planning and require a separately qualified adapter before native input.

In **Files → Runtime profile**, select a standalone Tauri test executable and save it. Use a trusted package with bundled frontend assets and all required sidecars. Saving pins the main executable's SHA-256. Review its dependencies separately. You can also approve a detected build from chat.

Each run requires SQL Server LocalDB and ODBC sqlcmd installed under Microsoft SQL Server in Program Files. QA Forge starts a unique instance and creates an empty database. It supplies the connection to the app through `ConnectionStrings__DefaultConnection`. The test backend must honor that setting, migrate the schema and seed any required test accounts. A new run starts empty, even when you continue the same conversation. No existing database is copied or selected.

QA Forge stages executables, DLLs and .NET dependency and runtime manifests beside the selected executable and under `bin`, `resources` and `runtimes`. It leaves settings and database files behind. Temporary files, WebView2 data and app-data environment variables point to run-specific folders. Cleanup removes the run copy and LocalDB instance. Reports and captured logs remain in the evidence folder.

This runs under your current Windows account. Windows profile APIs, the registry, network and host files remain accessible. Use only a build configured for disposable data. A successful LocalDB startup verifies database availability. It cannot prove the app used that connection or completed a requested operation.

### Explore a project

Open an approved local test checkout. QA Forge reads source and supported README files before it runs project QA. The graph includes source locations, entry points, routes, and declared MCP tools. Look in the business analysis report for cited setup and test instructions. README text is evidence only. Studio never executes instructions copied from documentation.

For **Start and check this project**, Windows Studio can offer a single approval for missing npm dependencies in the selected frontend and API. It uses `npm ci --ignore-scripts --no-audit --no-fund` with a supported lockfile. Existing node_modules directories stay untouched. Mixed package managers, incomplete installs and services without a clear startup command may require manual setup. Package downloads can use the network. The project’s own startup scripts run under your account.

The example cloud configuration uses your signed-in AGY adapter for model requests. It permits conversation, QA prompts, source context, browser observations and synthetic data. Use only projects approved for that transfer. Review **Settings → Data & Privacy** before opening confidential projects. Private sign-in and page crawling run locally.

| Chat request | What Studio checks |
| --- | --- |
| *Crawl this project* | Opens the local web target in a disposable browser and checks up to 12 static pages from the graph and visible links. |
| *Crawl MCP tools* | Lists source declarations and checks configured stdio servers. Without a configured server, only the source inventory is available. |
| *Check MCP tool fixture/echo* | Checks whether the named server advertises the tool. |
| *Check the login button* | Checks a sign-in separately using a disposable test account. |
| *Check new user registration* | Opens the registration page or tab and checks for a visible form. No account is created. |

The page crawl reports HTTP status, rendered content and control counts. It skips dynamic parameters, query links, external links and common action paths. It sends GET requests and runs the page's own JavaScript. Use only a test environment where page loads are safe. It does not click controls or submit forms. A successful crawl establishes page availability. Sign-in, permissions, writes and business rules need separate checks.

### Check sign-in on a local web project

Open the project folder and ask *Can I log in?* or *Check the login button*. Studio indexes the selected source, builds the project graphs and looks for a single local web target. For supported projects it can launch a nested Vite app and a separate Node API with a clear loopback address. Use an approved test checkout with isolated test data. Project scripts run locally and can access resources available to the current user.

Studio uses a unique sign-in route from the source graph or looks for a single sign-in link on the landing page. If one public sign-in route exists alongside role-specific portals, Studio uses the public route. For a specific portal, enter its full local URL in **Run options**. If it needs a test account, it asks after finding the form. Use the private fields for a disposable test account. If the address is already in use, Studio may need the exact test URL to identify the intended app.

On Windows, Studio encrypts the account entered in the private web login prompt for the current Windows user, workspace and page. Choose **Use saved login** to continue a later run with that account. Enter new credentials and choose **Continue test** to replace them. Credentials stay in local storage and out of chat and cloud requests.

A passing web check requires one successful local POST after the sign-in button is clicked, disappearance of the password form and a new sign-out control. Studio can observe a custom endpoint path on the selected local services. A dashboard request also requires a visible dashboard heading. Multiple matching requests or an unclear signed-in screen can leave the result inconclusive. Studio skips screenshots and process log capture for this private web check.

### Continue a desktop test at sign-in

Send the test request without a password. After project approval and planning, Studio opens the app and captures the landing screen when safe. If it finds a sign-in form and needs credentials, use the private fields below the conversation and choose **Continue test**. This resumes the same process and test database. The prompt stays open for up to two minutes within the run time limit. Choose **Stop** to cancel. The landing screenshot appears under evidence when the run finishes.

If the form remains visible after submission, check whether the test backend initializes a test account in an empty database. Studio does not automatically repeat an uncertain submission. A new retry starts a fresh run and does not reuse the previous password.

### First-time setup and assistant checks

On a fresh desktop run, Studio checks that the backend is connected to the run's private LocalDB and the supported account table is empty. It can then complete a recognized first-time administrator form using a random disposable account. It checks the saved account and the signed-in screen. For a login-button test it signs out and tests the real button separately. Other tasks continue in the new session.

When Studio cannot verify the connection, account schema, form or result, it shows instructions in chat. Complete the requested step inside the test app. Studio watches for the screen to change and resumes within the run deadline. It never automatically submits the setup form twice. Use only approved test builds. The connection check relies on the app honoring its configured connection and does not prevent other host access.

For a basic reply test, try *Login and check if the AI assistant replies properly*. Studio can ask for a unique code and check for the exact answer separately from the sent message. This measures responsiveness to one instruction. For an authorized test order, try *Login and create an order using the AI assistant*. Studio looks for a unique test name in the submitted message, the visible list and the disposable database. Missing proof leaves the result inconclusive. A chat confirmation alone cannot prove persistence.

### Verify login and dashboard access

Ask *Check the login button and can see the dashboard or not*. On a supported first-run screen Studio verifies the disposable account, signs out, signs back in with that account and checks for both a sign-out control and a visible dashboard heading outside navigation. A sidebar link alone is insufficient. The after-login screenshot is available for a generated test account when capture is safe.

For other tasks Studio keeps the established session. The local driver can restore a verified disposable account once if a sign-in screen returns. The planner receives session status without the account password. Private one-run credentials are never replayed automatically. Each new run still receives a fresh database and account.


### Check a registration form

Ask *Can you check whether new user registration works?* Studio first rebuilds the project graph. It uses a unique registration route or looks for a registration tab on the sign-in page. It checks the visible account field, password input and submit control in a disposable browser. An inconclusive account-creation result means the check stopped before submitting data. A separate, authorized end-to-end test needs an isolated backend and a way to verify the new account.

### Use a different project stack

Local browser checks can use an already running loopback HTTP URL in **Run options**. For automatic startup, Studio can recognize a single npm dev server using Vite or plain Next.js, Angular CLI, Vue CLI, Nuxt or Astro dev commands. The latter five get a temporary local port. A Node service with environment-based host and port settings can use a single local target declared in the selected Vite proxy configuration. Ambiguous services and unsupported launch commands need a runtime profile or a running URL.

Local login and registration checks work with cloud prompts disabled. For optional model-driven tests on approved projects, use **Settings → Data & Privacy**, choose allowed categories and select **Save privacy settings**. The Windows installer uses per-user settings. It does not copy developer credentials into the package.
