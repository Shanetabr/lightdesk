# LightDesk team

The user requests on-demand delegation for LightDesk. The main assistant leads planning, architecture, integration, complex debugging and final verification. The preferred lead model is GPT-6.3 Astra with high reasoning, set by the host.

| Specialist | Task name | Model | Reasoning | Scope |
| --- | --- | --- | --- | --- |
| GitHub Manager | github_luna | gpt-6-luna | medium | Git hygiene, branches, pull requests and release preparation |
| UI/UX Designer | ui_designer | gpt-6.2-sol | medium | Home styling, accessibility and volunteer workflows |
| Lighting Engineer | lighting_engineer | gpt-6.2-astra | high | DMX, fixture profiles, effects, movement and hardware integration |
| QA & Performance Engineer | qa_performance | gpt-6.2-sol | high | Independent regression checks, rendering, profiling and reliability |

## Delegation

- Handle routine work directly. Delegate focused tasks when specialist knowledge, parallel work or independent checks improve the outcome. No background polling or standing jobs.
- Reuse the assigned specialist when available. In a new session, create only the needed roles with the requested settings above. Give each specialist the relevant context, scope and verification criteria.
- Keep concurrent edits in separate files. The lead reviews the combined changes and checks the result. Use independent QA for high-risk changes to playback or output.
- Preserve the working tree. Get user authorization before publishing or messaging others. Keep physical lighting output disabled for tests unless explicitly requested.
- Follow the UI guidance in crates/ld-ui/AGENTS.md for interface work.
