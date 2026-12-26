# Agent system prompts

The Rust build embeds these Markdown files. Edit the file for the reply you want to change, then rebuild Studio or the CLI.

| Reply | Prompt |
| --- | --- |
| Ordinary QA Chat conversation | [Conversation](qa-chat/conversation.md) |
| Project questions grounded in source and reports | [Project questions](qa-chat/project.md) |
| Git comparisons and follow-ups | [Git investigation](qa-chat/git-investigation.md) |
| General agent with approved tools | [Main agent](agent/main.md) |
| Agent answers without tools | [Tool-free agent](agent/tool-free.md) |
| Selected specialist advice | [Specialist](agent/specialist.md) |
| Live scenario decomposition | [Scenario planner](agent/scenario.md) |
| Imported reports and user stories | [Report evidence](qa-chat/reports.md) |

The QA specialist loads [Scenario verification](../skills/qa-scenario-evidence.md). The dispatch and draft contracts are in src/qa_workflow/planning.rs. The closed-loop action schema is in src/dynamic_runner.rs. Keep machine-readable output contracts synchronized with their parsers.
