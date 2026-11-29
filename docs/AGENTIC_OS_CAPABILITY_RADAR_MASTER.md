# AGENTIC OS CAPABILITY RADAR & INTELLIGENCE RESEARCH MASTER
**Version:** 1.1 — expanded streaming, narration, thinking summaries, multimodal, protocols, model innovations and source directory  
**Targets:** Linux/Desktop Agentic OS · Android Agentic OS · Cross-device ecosystem  
**Purpose:** Discover, verify, evaluate, experiment with, and selectively integrate agent technologies and model capabilities. This is a research backlog and taxonomy, not a mandate to implement everything.

## Operating principles
- Model-agnostic; capability-first, not vendor-first.
- Discover → verify primary sources → compare against current architecture → evaluate risk and utility → prototype → benchmark → integrate or defer.
- Keep a capability registry, provenance, version, test results, permissions, and rollback path.
- Distinguish research claims, vendor claims, independent benchmarks, and locally measured results.
- Don't implement duplicates just because a new framework packages the same capability differently.
- Treat tool outputs, webpages, MCP servers, skills, plugins, and model-generated instructions as untrusted input.
- Expose **user-facing narration, progress, status, tool activity, and provider-authorized reasoning summaries**. Do not assume raw hidden chain-of-thought is available or appropriate to reveal; keep internal reasoning separate from concise explanations and summaries.
- Track dates and versions; verify release names and feature availability against official sources. Names/versions mentioned by the user may be aliases or unreleased; verify rather than assume.

---

# A. MASTER CAPABILITY TAXONOMY

## 1. Agent architectures and orchestration
- Single agent; multi-agent; hierarchical agents; supervisor/worker; planner/executor; manager/worker; subagent delegation; agent swarms; specialized roles; agent teams; debate; consensus; blackboard/shared-state; event-driven/reactive/proactive agents; recursive agents; long-horizon agents; persistent agents; task-specific agents; agent handoff; agent lifecycle; agent identity; dynamic agent spawning; agent pooling; parallel agents; nested agents; agent specialization; agent collaboration; adaptive orchestration; agent federation; distributed agents; agent-generated workflows; self-improving systems (governed).

## 2. Subagents
- Spawn/terminate; dynamic selection; task decomposition; contracts; roles; shared or isolated contexts; scoped memory; parallel execution; nested delegation; handoffs; results aggregation; supervisor monitoring; timeout/retry/cancel; budgets; resource quotas; permissions; provenance; attribution; failure recovery; quality evaluation; model selection; worker pools; agent discovery; dependency graphs; subagent streaming to UI; progress/activity events; subagent run IDs.

## 3. Planning and workflow engines
- Goal decomposition; hierarchical planning; DAGs; state machines; plan generation; plan critique; replanning; constraint planning; temporal planning; resource planning; deadlines; prioritization; dependency scheduling; branching; conditional execution; loops; workflow templates; workflow generation; durable workflows; checkpoints; replay; rollback; human-approval nodes; workflow versioning; execution tracing; workflow learning; plan verification; outcome-based planning.

## 4. Loop systems and loop transforms
- Agent loops; reasoning/planning/execution/reflection/verification/repair/research/memory loops; nested, parallel, adaptive, recurrent and recursive loops; loop transforms; loop split/merge/branch/prune/reorder/replace; transform composition; loop scheduling; dynamic iteration budgets; adaptive compute; convergence detection; oscillation/stagnation detection; early stopping; loop termination policies; state compression; checkpointing; loop recovery; loop cost and quality metrics; loop-aware routing/context/memory; trajectory replay; test-time compute scaling; recurrent-depth and weight-shared architectures; latent iterative refinement.
- Evaluate whether a transform changes an execution graph, a prompt/workflow, a model's inference process, or learned weights. These are different mechanisms and should not be conflated.

## 5. Skills and instruction packages
- Skill manifest; discovery; install/update/remove; versioning; dependency resolution; authoring; validation; activation/deactivation; hot reload; composition/chaining; skill search/index/ranking/recommendation; skill generation/adaptation; evaluations; permissions; sandbox; provenance; integrity/signatures; trust levels; compatibility; rollback; marketplace/registry; cross-agent sharing; skill-specific memory; reusable recipes; progressive disclosure of instructions; trigger matching; skill conflict resolution.

## 6. MCP (Model Context Protocol)
- Client/server; tools; resources; prompts; transports (STDIO and HTTP-based transports as current spec defines); initialization/capability negotiation; discovery; notifications; subscriptions; roots; sampling; elicitation; authentication/OAuth; authorization; server lifecycle; connection pooling; health checks; error handling; timeouts; cancellation; version compatibility; security; auditing; remote/local servers; registry/catalog; install/configure/update; tool schemas; resources search; MCP gateway/proxy; observability; tool annotations; permission scopes; server isolation; trust; rate limits; MCP-to-agent/skill/plugin/workflow adapters.
- Verify protocol revision and current terminology from the official spec before coding.

## 7. Plugins, extensions and capability packages
- Plugin manifest; registry/marketplace; discover/install/update/remove; dependency graph; version pinning; compatibility; lifecycle; init/shutdown; hot-loading; config; secrets; permissions; sandboxing; signing; provenance; trust scoring; health; telemetry; rollback; extension API; plugins that provide tools/skills/agents/workflows/MCP servers/UI panels; plugin testing; plugin review; extension conflict resolution.

## 8. Tool calling and tool runtime
- Function calling; structured arguments; tool registry/search/discovery; selection/routing; schema validation; partial argument streaming; tool chaining; parallel calls; dependency graphs; composition; result validation; retries; timeouts; cancellation; idempotency; caching; circuit breakers; backpressure; error normalization; authorization; risk classification; confirmation; sandboxing; provenance; audit; usage/cost/latency metrics; tool adapters; tool generation; tool testing; MCP-backed tools; remote tools; tools as workflows.

## 9. Workers, jobs and execution
- Persistent/ephemeral/background workers; worker pools; queues; priorities; autoscaling; concurrency limits; scheduling; task leasing; task persistence; checkpoints; resume; retries; backoff; dead-letter queues; cancellation; supervision; heartbeat/health; resource quotas; CPU/memory/network limits; worker isolation; load balancing; backpressure; local/cloud/hybrid execution; token/cost budgets; job status; execution logs; idempotent jobs; durable execution.

## 10. Hooks, events, triggers, automation
- Before/after agent, task, model, tool, skill, plugin, MCP, loop and worker hooks; error/retry/approval hooks; lifecycle hooks; event bus; pub/sub; event routing/filtering; event persistence/replay; event subscriptions; scheduled triggers; condition triggers; file/system/app/device events; notification events; cross-agent events; custom event schemas; event-driven agents; event priority; event correlation; event audit.

## 11. Scheduling
- Cron and interval; one-shot; time-zone-aware; calendar; event/condition-based; recurring; deadlines; priority; resource/battery/network-aware; model/cost-aware; adaptive schedules; task dependencies; persistent schedules; missed-run recovery; overlap policy; cancellation; scheduling telemetry.

## 12. Reasoning and problem solving
- Adaptive reasoning/effort; deliberation; decomposition; reflection; critique; verification; search; tree/graph search; best-of-N; beam search; Monte Carlo methods; hypothesis generation/testing; causal and counterfactual reasoning; mathematical/program-aided/tool-aided reasoning; model ensembles; consensus; debate; critic/verifier/judge; plan evaluation; uncertainty calibration; confidence estimates; self-consistency; reasoning strategy selection; test-time compute; latent reasoning; recursive reasoning; iterative refinement; evidence tracking; answer verification.

## 13. Memory and knowledge
- Working, short-/long-term; episodic, semantic, procedural, declarative; user/project/task/session memory; shared and agent-specific memory; cross-session/device; structured DB; relational; vector; graph; knowledge graph; hierarchical memory; RAG, graph RAG, agentic RAG, hybrid retrieval; semantic/keyword/temporal retrieval; ranking; consolidation; summarization; compression; pruning; decay; importance/relevance; deduplication; conflict resolution; provenance; verification; permissions; encryption; export/delete; memory agents; memory evaluation; retrieval traces.

## 14. Context engineering
- Context assembly/selection/ranking; budgets; window management; summarization; compression; pruning; compaction; refresh; caching/prompt caching; deduplication; isolation; inheritance; context handoff; subagent context construction; context checkpoints/reconstruction; context expiry; long-context strategies; retrieval-aware context; context conflict handling; provider-specific token accounting; cache-aware routing.

## 15. Model/provider routing and cooperation
- Model registry; provider abstraction; capability profiles; task/capability/quality/cost/latency/context/tool/modality routing; dynamic switching; fallback/failover; load balancing; ensemble; chains; debate/consensus; small-large collaboration; local-cloud hybrid; judge/critic/verifier/planner/executor/router roles; provider health; rate-limit/outage handling; budget controls; model benchmarking; API compatibility adapters; model version pinning; migration support.

## 16. Computer use, GUI and environment interaction
- Computer-use agents; desktop/browser/mobile; screen observation; screenshots; OCR; visual grounding; UI detection; accessibility trees; semantic/coordinate action; mouse/keyboard/touch/gestures; navigation; form filling; app/window switching; clipboard; files; terminal; action planning; state verification; screenshot comparison; error recovery; environment state; action risk controls; permissions; approvals; audit; replay; sandboxing; browser automation; UI testing; screen streaming; action streaming; vision-action loops.

## 17. Multimodal intelligence
- Image understanding/generation/editing; OCR; documents/PDF; audio perception; speech recognition; TTS; speech-to-speech; voice activity detection; audio streaming; real-time voice; video understanding/summarization/search/generation; live video; spatial/3D; motion; sensor fusion; cross-modal reasoning; multimodal memory/retrieval; audio-video synchronization; streaming partial transcripts and modality events.

## 18. Agent protocols and interop
- MCP; A2A; ACP; AG-UI; A2UI; UCP; AP2; other emerging standards. Research agent discovery, identity, capability cards, task contracts, messaging, handoff, state transfer, auth, trust, remote execution, UI events, human-agent interaction. Verify each protocol's official status, scope, version, and overlaps; don't assume all are equivalent or mature.

## 19. Security, trust and governance
- Least privilege; capability security; permissions/scopes; approval gates; risk classification; policy engines; prompt-injection defense; indirect injection; untrusted data boundaries; tool-output sanitization; secret vault; authn/authz; encryption; sandbox/container/process/files/network isolation; extension signing; supply-chain security; audit trails; reversible actions; undo/rollback; kill switch; rate/resource/time/token/cost limits; trust levels; agent identity; provenance; privacy; data retention/deletion; user consent; safety testing; red-team tests; incident response.

## 20. Evaluation and observability
- Benchmarks; task success; tool-use; coding; computer-use; mobile; multimodal; long-horizon; regression; unit/integration/E2E; simulations; synthetic test generation; trajectory evaluation; agent trace; event logs; distributed tracing; metrics; dashboards; alerts; latency; throughput; token/cost; tool reliability; loop convergence; duplicate reasoning; intervention rate; recovery; hallucination/error; model drift; reproducibility; replay; root cause; evaluator/judge; human review; benchmark contamination checks.

## 21. Self-improvement and adaptation
- Self-evaluation/critique/correction/debugging/repair; prompt/tool/skill/workflow/loop/context/memory optimization; failure-driven and feedback-driven learning; preference learning; continual/online adaptation; experience replay; successful trajectory reuse; failure analysis; synthetic curricula; candidate generation/evaluation; A/B testing; sandbox; staged rollout; provenance; rollback; governance; improvement metrics. Keep changes gated and independently tested.

## 22. Android-specific systems
- Kotlin/Java runtime; services; bound/foreground services (policy-compliant); WorkManager/JobScheduler/AlarmManager; lifecycle/process recovery; persistent tasks; battery/Doze-aware execution; network-aware/offline; accessibility service and node tree; screen capture/MediaProjection (consent and OS restrictions); UI automation; intents/deep links/app shortcuts; notification access/actions; clipboard (platform restrictions); SAF/content providers/share intents; permission UX; camera/mic; sensors; voice; on-device inference; local models; embeddings/vector storage; LiteRT/MediaPipe/ML Kit and current Android AI APIs; GPU/NPU acceleration; quantization; model loading; local/cloud fallback; Android app context; cross-app workflows; device state; phone-PC delegation; mobile worker nodes; security/privacy.
- Investigate automation projects and benchmark frameworks, but validate their permissions, supported Android versions, reliability and licensing.

## 23. Linux/Desktop systems
- Desktop agents; GUI automation/accessibility; screen observation; window management; mouse/keyboard; clipboard; file manager; terminal/shell; process/service management; package managers; browser; IDE; codebase; Git; build/test/debug; container/sandbox; filesystem watcher; system events; daemon/service; background worker; notification; system monitor; environment adapters; desktop-specific safety and permission boundaries.

## 24. Cross-device and distributed agents
- Device discovery; agent discovery; authentication; authorization; secure transport; capability negotiation; shared registry; shared skills; shared memory; task queue; delegation; handoff; migration; context transfer; state sync; offline sync; network-aware routing; phone/PC/cloud worker roles; distributed scheduling; fault tolerance; remote tools; observability; encryption; device trust; revocation.

## 25. Cloud, edge and local inference
- Local model runtimes; cloud inference; edge; hybrid; model serving; batching; KV cache; quantization; speculative decoding; GPU/NPU; CPU fallback; model load/unload; memory pressure; routing; privacy controls; offline; sync; cost/latency tradeoffs; serving frameworks; inference profiling.

---

# B. STREAMING, LIVE NARRATION, THINKING SUMMARIES & REAL-TIME AGENT UI (EXPANDED)

Streaming is not just token-by-token text. Design a typed event system that can represent the full agent run, while keeping provider-specific adapters.

## 26. Streaming modes
- [ ] Text token/delta streaming
- [ ] Structured output streaming
- [ ] JSON/argument streaming
- [ ] Tool-call streaming
- [ ] Tool-result streaming
- [ ] Reasoning/thinking-summary streaming where provider permits
- [ ] Agent progress streaming
- [ ] Status/narration streaming
- [ ] Activity streaming
- [ ] Subagent streaming
- [ ] Multimodal streaming
- [ ] Image/frame streaming
- [ ] Audio chunk streaming
- [ ] Speech/transcript streaming
- [ ] Video/live frame streaming
- [ ] Sources/citations streaming
- [ ] Usage/token telemetry streaming
- [ ] Custom UI data streaming
- [ ] Workflow state streaming
- [ ] Event stream rather than plain text

## 27. Agent narration and progress (user-facing)
Implement a separate narration/activity channel. Examples:
- “Understanding the request”
- “Checking project files”
- “Planning the approach”
- “Delegating to 3 agents”
- “Research agent is searching documentation”
- “Worker is implementing module X”
- “Running tests”
- “Tool execution needs approval”
- “Waiting for a remote worker”
- “Reviewing the result”
- “Retrying because the command failed”
- “Completed: tests passed”
- “Blocked: permission required”

Features:
- [ ] Narration events distinct from assistant answer text
- [ ] Progress indicators (stage, percent only when measurable, or indeterminate)
- [ ] Activity feed/timeline
- [ ] Human-readable status labels
- [ ] Estimated remaining time only when defensible
- [ ] Task tree and subtask status
- [ ] Agent attribution
- [ ] Tool attribution
- [ ] Visible action summaries
- [ ] Expandable tool details
- [ ] User approval cards
- [ ] Error/blocked states
- [ ] Retry status
- [ ] Cancellation
- [ ] Pause/resume
- [ ] Keep-alive for long jobs
- [ ] Notification updates for background work
- [ ] Final result separate from progress feed
- [ ] Persist event history
- [ ] Resume/reconnect and replay
- [ ] Privacy filtering of narration

## 28. Thinking/reasoning stream (careful provider-specific design)
- [ ] Provider capability flag for reasoning output
- [ ] Reasoning effort controls
- [ ] Provider-provided thought/reasoning summaries
- [ ] Separate reasoning-summary stream channel
- [ ] Reasoning block start/delta/end events
- [ ] Reasoning summary attribution and model metadata
- [ ] Signature/opaque reasoning metadata handling if API requires it
- [ ] Treat provider's hidden reasoning as unavailable unless API explicitly exposes an approved summary or other field
- [ ] Never fabricate “thinking” as if it came from the model
- [ ] Keep private/internal reasoning separate from user-facing concise explanations
- [ ] UI setting to show/hide supported reasoning summaries
- [ ] Redaction and access control
- [ ] Avoid logging sensitive reasoning data by default
- [ ] Provider/model support matrix
- [ ] Fallback to status narration if reasoning summary is unavailable

## 29. Stream lifecycle and event taxonomy
Create a normalized internal event schema with equivalents of:
- `run.created`, `run.started`, `run.completed`, `run.failed`, `run.cancelled`
- `step.started`, `step.completed`, `step.failed`
- `agent.started`, `agent.updated`, `agent.completed`, `agent.failed`
- `subagent.started`, `subagent.progress`, `subagent.completed`, `subagent.failed`
- `activity.snapshot`, `activity.delta`
- `status.updated`
- `narration.started`, `narration.delta`, `narration.completed`
- `message.started`, `message.delta`, `message.completed`
- `reasoning_summary.started`, `.delta`, `.completed` (only if supported/authorized)
- `tool_call.started`, `.arguments_delta`, `.arguments_ready`, `.approval_required`, `.executing`, `.result`, `.failed`
- `source.found`, `citation.added`
- `audio.started`, `audio.delta`, `audio.completed`
- `transcript.delta`, `transcript.completed`
- `image/frame/video/audio modality events`
- `usage.updated`
- `warning`, `error`
- `interrupt.requested`, `interrupt.acknowledged`
- `checkpoint.created`
- `stream.reconnected`, `stream.replayed`
- `custom event`

Do not force every provider's event names to be identical at the wire layer. Preserve original events and normalize them into a common envelope with provider metadata.

## 30. Streaming protocol and transport
- [ ] Server-Sent Events (SSE)
- [ ] WebSockets
- [ ] HTTP streaming
- [ ] WebRTC for low-latency realtime media where appropriate
- [ ] Provider-native streams
- [ ] Internal event bus
- [ ] UI stream protocol
- [ ] Sequence numbers
- [ ] Event IDs
- [ ] Ordering
- [ ] Resume/reconnect
- [ ] Replay
- [ ] Heartbeats/keep-alives
- [ ] Partial chunk assembly
- [ ] Backpressure
- [ ] Buffering
- [ ] Flow control
- [ ] Cancellation propagation
- [ ] Stream timeouts
- [ ] Terminal event handling
- [ ] Error-after-start handling
- [ ] Duplicate event handling
- [ ] Idempotent event processing
- [ ] Event persistence
- [ ] Durable stream/event log
- [ ] Transport security
- [ ] Authenticated stream connections
- [ ] Mobile network interruptions
- [ ] Offline reconnect
- [ ] Foreground/background transitions

## 31. Streaming tool calls
- [ ] Tool call identity
- [ ] Tool name event
- [ ] Partial arguments
- [ ] JSON accumulation
- [ ] Incremental parsing
- [ ] Schema validation after completion
- [ ] UI display of tool arguments
- [ ] Approval before execution when risky
- [ ] Tool execution event
- [ ] Live output
- [ ] Tool progress
- [ ] Tool result
- [ ] Tool error
- [ ] Retry events
- [ ] Cancellation
- [ ] Multiple concurrent calls
- [ ] Tool-call ordering/dependencies
- [ ] Tool-call attribution to model/agent
- [ ] Redaction of secrets in UI
- [ ] Don't execute malformed partial JSON

## 32. Streaming multi-agent UI
- [ ] Agent roster
- [ ] Agent states
- [ ] Parent/child tree
- [ ] Task assignment events
- [ ] Delegation and handoff
- [ ] Per-agent activity
- [ ] Per-agent output streams
- [ ] Tool calls attributed to worker
- [ ] Shared timeline
- [ ] Aggregated progress
- [ ] Conflict/consensus events
- [ ] Worker failure
- [ ] Worker retry
- [ ] Worker cancellation
- [ ] Worker resource/token usage
- [ ] Visibility controls
- [ ] User can inspect or collapse agents
- [ ] Main agent summary
- [ ] Final synthesized answer

## 33. Streaming multimodal and voice
- [ ] Streaming audio input
- [ ] Streaming transcription
- [ ] Partial transcript
- [ ] Final transcript
- [ ] Speech output chunks
- [ ] Audio generation events
- [ ] Text/audio alignment
- [ ] Speaker IDs
- [ ] Voice activity detection
- [ ] Interruptible playback
- [ ] Barge-in
- [ ] Turn detection
- [ ] Audio session state
- [ ] Realtime conversation
- [ ] Live video frames
- [ ] Frame timestamps
- [ ] Image input chunks
- [ ] Multimodal event ordering
- [ ] Live tool invocation during audio conversation
- [ ] Network jitter handling
- [ ] Mobile battery/network adaptation

## 34. UI rendering of live agent streams
- [ ] Streaming text
- [ ] Markdown incremental rendering
- [ ] Code block handling
- [ ] Structured cards
- [ ] Activity timeline
- [ ] Progress bar or indeterminate state
- [ ] Tool call cards
- [ ] Tool result cards
- [ ] Approval cards
- [ ] Reasoning-summary collapsible panel (when supported)
- [ ] Agent/subagent tree
- [ ] Source/citation cards
- [ ] Image/media parts
- [ ] Audio player/voice visualizer
- [ ] Transcript
- [ ] Status pill
- [ ] Error/retry UI
- [ ] Cancel/pause/resume
- [ ] Reconnection state
- [ ] Stream completion
- [ ] Accessibility
- [ ] Screen-reader announcements
- [ ] Reduced-motion support
- [ ] Mobile responsive layout
- [ ] Persisted rendering after app restart

## 35. Streaming observability
- [ ] Time to first token/event
- [ ] Time to first narration
- [ ] Time to first tool event
- [ ] Inter-event latency
- [ ] Token throughput
- [ ] Stream duration
- [ ] Event counts
- [ ] Lost/duplicate events
- [ ] Reconnection count
- [ ] Buffer sizes
- [ ] Tool latency
- [ ] Per-step usage
- [ ] Provider/model
- [ ] Error codes
- [ ] User interruption
- [ ] Cancellation
- [ ] UI render latency
- [ ] Audio latency
- [ ] End-to-end latency
- [ ] Privacy-aware telemetry

## 36. Streaming implementation priorities
**P0:** Normalized event envelope, text deltas, tool lifecycle, run/step lifecycle, errors, cancel, final event, event persistence.  
**P1:** Status narration, progress/activity, subagent events, tool-argument deltas, approvals, reconnect/resume, UI timeline.  
**P2:** Supported thought summaries, multimodal stream, voice, custom data events, event replay, richer observability.  
**P3:** Distributed event streaming, cross-device live delegation, advanced event analytics, adaptive stream policies.

---

# C. MODEL AND PROVIDER CAPABILITY RADAR

For every release, examine: model architecture; reasoning mode; thinking/summary exposure; streaming event schema; tool calling; partial tool arguments; parallel tool calls; computer use; browser use; MCP; skills; shell/code execution; hosted sandbox; context length; context caching; memory/persistence; multimodal input/output; audio/live; video; image generation; structured output; JSON; model routing; agent handoffs; long-horizon task reliability; interruption/steering; latency; throughput; pricing; rate limits; safety; open weights; local runtime; quantization; fine-tuning/distillation; benchmarks; SDK/API changes; deprecations.

Model families to monitor (maintain current versions rather than hardcoded snapshots):
- OpenAI GPT, reasoning, coding, multimodal, real-time/voice, agents and API releases
- Anthropic Claude, thinking, computer use, coding, agent SDK, MCP and API releases
- Google Gemini, reasoning, multimodal, Live API, computer use, ADK and model releases
- Z.ai GLM family, coding/agent capabilities, recurrent/loop architectures and release notes
- DeepSeek models, reasoning, coding, open weights, API and research
- Alibaba Qwen models, coding, multimodal, agentic and open-weight releases
- Meta Llama and related open models
- xAI Grok and agent/coding/multimodal capabilities
- Mistral models and APIs
- Microsoft Phi and agent tooling
- NVIDIA models, inference stacks, agent platforms and robotics
- Cohere models and enterprise/agent APIs
- Hugging Face/open model ecosystem
- Emerging providers and specialized models (vision, OCR, audio, speech, video, embeddings, rerankers)

For each innovation: primary source; release date; verified availability; capability; API/tool interface; model compatibility; limitations; benchmark; local experiment; potential Linux/Android impact; implementation proposal; integration cost; safety; decision.

## Specific architecture topics to investigate
- Loop Transformers / recurrent depth / weight sharing / iterative hidden-state refinement
- Adaptive computation and test-time scaling
- KV-cache and attention efficiency
- Context compression and retrieval
- Long-horizon planning and agent reliability
- Computer-use and visual grounding
- Streaming tool-use and mid-turn steering
- Reasoning summaries vs raw reasoning
- Persistent agent state
- Agentic RL and trajectory learning
- World models and simulation
- Multimodal real-time agents
- Local inference and edge models
- Model ensembles and model routing
- Agent-to-agent collaboration and interoperability

---

# D. FRAMEWORKS, RUNTIMES AND IMPLEMENTATIONS TO SCOUT

Compare—not blindly adopt:
- OpenAI Agents SDK; Responses API; Codex/harness patterns
- Anthropic Agent SDK; Claude Code; computer-use and tool patterns
- Google Agent Development Kit (ADK); Gemini API/Interactions/Live; computer-use patterns
- LangGraph; LangChain
- Microsoft Agent Framework; AutoGen; Semantic Kernel
- CrewAI
- LlamaIndex
- Haystack
- Pydantic AI
- Mastra
- Agno
- Letta/MemGPT concepts
- Temporal; Prefect; Dagster
- Ray
- LiteLLM
- vLLM
- Ollama
- llama.cpp
- Hugging Face agent tooling
- Android/Kotlin agent runtimes
- Open-source harnesses and capability registries

For each: runtime model, state, streaming, tool support, MCP, subagents, memory, skills, persistence, workflow durability, safety, observability, platform, license, maturity, benchmark, integration fit.

---

# E. ANDROID-SPECIFIC RESEARCH CHECKLIST

## OS integration
- Android service lifecycle
- Foreground-service types/policy
- WorkManager durable work
- JobScheduler/AlarmManager
- Process death/recovery
- Doze and battery optimizations
- Network constraints
- Notifications and notification actions
- App intents/deep links
- App shortcuts
- Content providers
- SAF and user-mediated file access
- Permission flows
- Accessibility APIs
- MediaProjection user consent
- Camera/mic access
- Sensors
- Local databases and encrypted storage

## Android agent behavior
- Screen observe/understand
- Accessibility tree parsing
- Vision/OCR fallback
- UI actions and gestures
- App launch/navigation
- UI state verification
- Screen-change detection
- Task checkpoints
- Agent background work
- Persistent task status
- User notifications for ongoing work
- Stop/interrupt control
- Cross-app workflow
- Mobile voice
- Offline agent mode
- On-device model inference
- Local embeddings
- Hybrid cloud/local routing
- Mobile-to-desktop task handoff
- Phone as distributed worker

## Libraries and platforms to evaluate
- Android native APIs and Android AI documentation
- AccessibilityService and UI Automator
- WorkManager
- MediaProjection
- LiteRT
- MediaPipe
- ML Kit
- Android on-device model offerings (verify availability/device support)
- Kotlin/Java agent frameworks and JVM runtimes
- ARTEMIS (Google Android automation research/repository; verify status and requirements)
- Open-source Android agent projects; evaluate reliability, license, security, device/version compatibility

---

# F. LINUX/DESKTOP RESEARCH CHECKLIST
- Desktop UI and accessibility automation
- Browser automation
- Terminal/shell agent
- File-system agent
- IDE/code agent
- Git operations
- Build/test/debug
- Package management
- Process and service management
- System monitor and telemetry
- Window/screen management
- Clipboard
- GUI actions and verification
- Desktop notifications
- Daemon/worker architecture
- Sandboxes/containers
- Local inference
- Remote execution
- Linux event system
- Environment adapters (X11/Wayland/desktop-specific)
- Permission boundaries and audit
- Reversible system actions
- Cross-device agent communication

---

# G. PROTOCOL AND INTERFACE RADAR

Research current status/version and actual scope of:
- MCP — model-to-tools/context server interface
- A2A — agent-to-agent communication
- ACP — agent/client protocol; distinguish similarly named protocols and project origins
- AG-UI — agent-to-frontend event protocol
- A2UI — agent-driven UI description/rendering
- UCP — commerce-related protocol if relevant
- AP2 — agent payments/transactions; high-risk domain, investigate security and governance
- Agent Skills specification
- OpenAPI/function schemas
- JSON Schema
- SSE
- WebSockets
- WebRTC
- provider-native streaming protocols
- UI stream protocols
- event schemas and workflow/task contracts

Avoid treating acronym collisions as the same protocol. Verify official docs, governance, version, maturity, security, and implementer ecosystem.

---

# H. SOURCE DIRECTORY (PRIMARY AND REFERENCE LINKS)

## Model providers / official documentation
OpenAI:
- https://openai.com/
- https://developers.openai.com/
- https://developers.openai.com/api/docs/guides/streaming-responses
- https://developers.openai.com/api/docs/guides/tools
- https://openai.github.io/openai-agents-python/
- https://openai.github.io/openai-agents-js/

Anthropic:
- https://www.anthropic.com/
- https://docs.anthropic.com/
- https://platform.claude.com/docs/en/build-with-claude/streaming
- https://platform.claude.com/docs/en/about-claude/models/extended-thinking-models
- https://docs.anthropic.com/en/docs/agents-and-tools/claude-agent-sdk/overview
- https://docs.anthropic.com/en/docs/agents-and-tools/computer-use

Google:
- https://ai.google.dev/
- https://ai.google.dev/gemini-api/docs
- https://ai.google.dev/gemini-api/docs/streaming
- https://ai.google.dev/gemini-api/docs/live
- https://ai.google.dev/gemini-api/docs/function-calling
- https://google.github.io/adk-docs/
- https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/computer-use

Z.ai / GLM:
- https://z.ai/
- https://docs.z.ai/
- https://z.ai/blog/

DeepSeek:
- https://www.deepseek.com/
- https://api-docs.deepseek.com/
- https://github.com/deepseek-ai

Qwen:
- https://qwen.ai/
- https://qwen.readthedocs.io/
- https://github.com/QwenLM

Meta:
- https://ai.meta.com/
- https://github.com/meta-llama

xAI:
- https://x.ai/
- https://docs.x.ai/

Mistral:
- https://mistral.ai/
- https://docs.mistral.ai/

Microsoft:
- https://learn.microsoft.com/azure/ai/
- https://github.com/microsoft/agent-framework
- https://github.com/microsoft/autogen
- https://learn.microsoft.com/semantic-kernel/

NVIDIA:
- https://developer.nvidia.com/ai
- https://github.com/NVIDIA

Cohere:
- https://cohere.com/
- https://docs.cohere.com/

Hugging Face:
- https://huggingface.co/
- https://huggingface.co/docs
- https://huggingface.co/agents

## Protocols and specifications
- MCP: https://modelcontextprotocol.io/
- A2A: https://a2a-protocol.org/
- Agent Skills: https://agentskills.io/
- AG-UI: https://docs.ag-ui.com/
- A2UI: https://a2ui.org/ (verify official current project docs)
- OpenAPI: https://www.openapis.org/
- JSON Schema: https://json-schema.org/
- W3C: https://www.w3.org/
- IETF RFCs: https://www.rfc-editor.org/

## Agent frameworks and runtimes
- LangGraph: https://langchain-ai.github.io/langgraph/
- LangChain: https://docs.langchain.com/
- CrewAI: https://docs.crewai.com/
- LlamaIndex: https://docs.llamaindex.ai/
- Haystack: https://docs.haystack.deepset.ai/
- Pydantic AI: https://ai.pydantic.dev/
- Mastra: https://mastra.ai/docs
- Agno: https://docs.agno.com/
- Letta: https://docs.letta.com/
- Temporal: https://docs.temporal.io/
- Prefect: https://docs.prefect.io/
- Dagster: https://docs.dagster.io/
- Ray: https://docs.ray.io/
- LiteLLM: https://docs.litellm.ai/
- vLLM: https://docs.vllm.ai/
- Ollama: https://docs.ollama.com/
- llama.cpp: https://github.com/ggml-org/llama.cpp

## Streaming, agent UI, narration and events
- OpenAI streaming guide: https://developers.openai.com/api/docs/guides/streaming-responses
- OpenAI Responses streaming event reference: https://developers.openai.com/api/reference/resources/responses/streaming-events
- OpenAI Agents SDK streaming: https://openai.github.io/openai-agents-js/guides/streaming/
- Anthropic streaming: https://platform.claude.com/docs/en/build-with-claude/streaming
- Anthropic extended thinking: https://platform.claude.com/docs/en/about-claude/models/extended-thinking-models
- Gemini streaming: https://ai.google.dev/gemini-api/docs/streaming
- Gemini Live: https://ai.google.dev/gemini-api/docs/live
- Vercel AI SDK streaming: https://ai-sdk.dev/docs/ai-sdk-ui/stream-protocol
- Vercel custom data streaming: https://ai-sdk.dev/docs/ai-sdk-ui/streaming-data
- Vercel agent UI stream: https://ai-sdk.dev/docs/reference/ai-sdk-core/create-agent-ui-stream
- LangChain streaming: https://docs.langchain.com/oss/python/langchain/streaming
- AG-UI: https://docs.ag-ui.com/
- WebSockets: https://developer.mozilla.org/en-US/docs/Web/API/WebSockets_API
- SSE: https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events
- WebRTC: https://webrtc.org/

## Android
- Android developer: https://developer.android.com/
- Android AI: https://developer.android.com/ai
- Android ML: https://developer.android.com/ai/ml
- Accessibility: https://developer.android.com/guide/topics/ui/accessibility
- Accessibility service: https://developer.android.com/guide/topics/ui/accessibility/service
- UI Automator: https://developer.android.com/training/testing/other-components/ui-automator
- WorkManager: https://developer.android.com/topic/libraries/architecture/workmanager
- Foreground services: https://developer.android.com/develop/background-work/services/foreground-services
- MediaProjection: https://developer.android.com/media/grow/media-projection
- Storage Access Framework: https://developer.android.com/guide/topics/providers/document-provider
- LiteRT: https://ai.google.dev/edge/litert
- MediaPipe: https://ai.google.dev/edge/mediapipe
- ML Kit: https://developers.google.com/ml-kit
- ARTEMIS repository: https://github.com/google/artemis

## Linux / desktop
- Linux kernel docs: https://docs.kernel.org/
- Freedesktop: https://www.freedesktop.org/
- Wayland: https://wayland.freedesktop.org/
- X.Org: https://www.x.org/
- Playwright: https://playwright.dev/
- Selenium: https://www.selenium.dev/
- Browser automation ecosystem: https://github.com/topics/browser-automation

## Research, papers and discovery
- arXiv: https://arxiv.org/
- Google Scholar: https://scholar.google.com/
- OpenReview: https://openreview.net/
- Semantic Scholar: https://www.semanticscholar.org/
- Papers with Code: https://paperswithcode.com/
- Hugging Face Papers: https://huggingface.co/papers
- Hugging Face models: https://huggingface.co/models
- GitHub: https://github.com/
- GitHub Trending: https://github.com/trending
- GitHub AI agents: https://github.com/topics/ai-agents
- GitHub agent topic: https://github.com/topics/agent
- GitHub MCP topic: https://github.com/topics/mcp
- GitHub multi-agent topic: https://github.com/topics/multi-agent
- GitHub LLM topic: https://github.com/topics/llm

## Additional curated ecosystem maps (verify individual entries)
- Awesome Agent Harness: https://github.com/Gloriaameng/Awesome-Agent-Harness
- Awesome Agent Cortex: https://github.com/0xNyk/awesome-agent-cortex
- AI Agent Frameworks list: https://github.com/aglio-lab/ai-agent-frameworks

---

# I. MODEL RELEASE RECORD TEMPLATE

For each release, create a dated record:

**Provider/model/version:**  
**Release date:**  
**Primary announcement:**  
**Official docs/API:**  
**Research paper:**  
**GitHub/SDK:**  
**Verified status:** Released / Preview / Research / Restricted / Unknown

### New capabilities
- Reasoning architecture:
- Adaptive thinking/effort:
- Thinking summary / narration:
- Streaming event support:
- Tool calling:
- Partial tool argument streaming:
- Parallel tools:
- Computer use:
- Browser:
- MCP:
- Skills:
- Shell/code execution:
- Hosted environment:
- Context and memory:
- Multimodal:
- Audio/voice:
- Video:
- Image:
- Long-horizon agent:
- Agent coordination:
- Interruption/steering:
- Structured output:
- Local/open weights:
- Fine-tuning/distillation:
- Performance/cost:
- Safety:
- API/SDK changes:
- Deprecations:

### Integration assessment
- Linux project relevance:
- Android project relevance:
- Shared architecture relevance:
- Novelty vs existing features:
- Required dependencies:
- Security considerations:
- Cost/latency impact:
- Prototype:
- Benchmarks:
- Decision:
- Rationale:
- Follow-up:

---

# J. CAPABILITY ASSESSMENT TEMPLATE

**Capability:**  
**Category:**  
**Discovery timestamp:**  
**Source links:**  
**Evidence type:** Official documentation / paper / repo / benchmark / firsthand test

**Description:**  
**Problem addressed:**  
**Mechanism:**  
**Architecture:**  
**API/interface:**  
**Platform support:**  
**Model requirement:**  
**Local/cloud/hybrid:**  
**Dependencies:**  
**License:**  
**Maturity:** Research / prototype / beta / production  
**Security/trust:**  
**Performance:**  
**Cost:**  
**Limitations:**  
**Novelty:**  
**Existing implementation overlap:**  
**Linux relevance:**  
**Android relevance:**  
**Cross-device relevance:**  
**Loop-transform relevance:**  
**Integration complexity:** Low / Medium / High / Architectural  
**Priority:** P0 / P1 / P2 / P3 / P4  
**Decision:** Integrate / Prototype / Benchmark / Research / Defer / Reject  
**Implementation proposal:**  
**Tests and benchmark:**  
**Rollback plan:**  
**Notes:**

---

# K. CAPABILITY REGISTRY SCHEMA

Each registered capability should carry:
- ID/name/category/description
- version and provider
- implementation module and entrypoint
- required models and dependencies
- platform/environment
- input/output schema
- permissions and risk classification
- trust level and provenance
- local/cloud/offline behavior
- latency/cost/resource estimates
- quality/reliability metrics
- availability and health state
- config and feature flags
- compatibility
- documentation and tests
- enabled/disabled state
- update timestamp
- changelog
- rollback target

Capability discovery should be dynamic, but execution must be governed by policy, permissions, compatibility, health, and explicit risk controls.

---

# L. DISCOVERY AND INTEGRATION PIPELINE

1. Discover release, paper, repository, protocol, or feature.
2. Capture source URLs, date, author/provider and version.
3. Verify using primary sources.
4. Extract claimed capabilities.
5. Identify actual interface and implementation availability.
6. Classify in this taxonomy.
7. Check existing registry and code for overlap.
8. Distinguish genuinely new capability from rebranding.
9. Evaluate maturity, license, security, dependency and platform.
10. Score relevance to Android, Linux, shared architecture, loop transforms.
11. Prototype in isolation.
12. Test against baseline.
13. Measure reliability, latency, cost, token use and resource footprint.
14. Conduct security review.
15. Decide integrate, prototype further, watch or reject.
16. Implement behind a feature flag where appropriate.
17. Add tests, docs, telemetry and rollback.
18. Update registry, roadmap, architecture diagrams and changelog.
19. Revisit deferred capabilities when conditions change.

## Suggested scoring (0–5 each)
- Novelty
- User/project impact
- Reliability evidence
- Integration fit
- Android feasibility
- Linux feasibility
- Cost efficiency
- Security maturity
- Maintenance burden (reverse score)
- Duplication (reverse score)

Don't let a numeric score replace engineering judgment.

---

# M. IMPLEMENTATION ROADMAP

## P0 — Core runtime
- Unified capability registry
- Agent lifecycle and run state
- Model/provider abstraction
- Tool registry and schema validation
- Task persistence/checkpoint
- Permission and policy layer
- Observability
- Context/memory foundation
- Normalized stream event envelope
- Run/step/tool lifecycle streaming
- Cancellation and finalization

## P1 — Agent ecosystem
- Subagents
- Skills
- MCP
- Plugin/extensions
- Workers and queues
- Hooks/events
- Scheduling
- Workflow engine
- Progress/narration stream
- Activity timeline
- Tool argument/result streaming
- Agent/subagent UI
- Reconnect and persistence

## P2 — Advanced intelligence
- Model router
- Multi-model collaboration
- Adaptive reasoning
- Reflection and verification
- Loop transforms
- Dynamic compute
- Memory consolidation
- RAG/graph retrieval
- Thought summaries where supported
- Evaluation and benchmark suite

## P3 — Environment and multimodal
- Computer use
- Browser
- Desktop automation
- Android accessibility
- Visual grounding
- Audio/voice
- Live multimodal stream
- UI verification
- Local model execution
- Cross-device delegation

## P4 — Distributed and adaptive ecosystem
- Device/agent discovery
- Remote workers
- Shared capability registry
- Shared memory
- Distributed task queue
- Agent protocol interoperability
- Capability discovery automation
- Research/release radar
- Automated proposals
- Controlled self-evolution

---

# N. RESEARCH RADAR OPERATING PROCEDURE

For continuous research, scan:
- Official provider release notes, model cards and API changelogs
- Protocol specifications and standards updates
- Research papers and conference proceedings
- GitHub trending, topics, releases and active repos
- Framework documentation and release notes
- Android platform/AI updates
- Local inference and edge AI releases
- Benchmarks and independent evaluations
- Security advisories

**Weekly digest:** highest-value discoveries, sources, capabilities, project relevance, evidence, recommended experiments, and what changed from previous scan.

**Urgent alert criteria:** significant new agent architecture; major computer-use/GUI ability; new protocol/standard; breakthrough in recurrent/loop/adaptive reasoning; major streaming or real-time multimodal capability; new Android automation/inference capability; high-value framework; security vulnerability affecting existing stack.

**Do not spam:** include only verified changes and meaningful capabilities; consolidate minor updates.

---

# O. FINAL SYSTEM OBJECTIVE

Build an adaptive, model-independent Agentic OS ecosystem for Linux and Android that can:
- Discover capabilities and model innovations
- Understand its own capability registry
- Reason and plan
- Delegate to agents and workers
- Use tools, skills, MCP and plugins
- Stream text, status, narration, progress, tools and supported thought summaries
- Operate GUIs and system interfaces with authorization
- Handle multimodal input/output
- Preserve memory and task state
- Transform and optimize execution loops
- Coordinate across devices
- Evaluate results
- Improve through controlled experimentation
- Safely integrate new intelligence over time

**The goal is not feature accumulation. The goal is durable, measurable, safe capability growth.**


## P. SOURCE DIRECTORY — REFERENCE INDEX

Use these as starting points. Verify the exact document, current release, and feature availability before implementing. Links are curated references; not every page was individually audited in this document.

- [OpenAI — streaming Responses guide](https://developers.openai.com/api/docs/guides/streaming-responses)
- [OpenAI — streaming events reference](https://developers.openai.com/api/reference/resources/responses/streaming-events)
- [OpenAI Agents SDK — streaming](https://openai.github.io/openai-agents-js/guides/streaming/)
- [Anthropic — streaming](https://platform.claude.com/docs/en/build-with-claude/streaming)
- [Anthropic — extended thinking](https://platform.claude.com/docs/en/about-claude/models/extended-thinking-models)
- [Gemini — streaming interactions](https://ai.google.dev/gemini-api/docs/streaming)
- [Gemini — Live API](https://ai.google.dev/gemini-api/docs/live)
- [Vercel AI SDK — stream protocol](https://ai-sdk.dev/docs/ai-sdk-ui/stream-protocol)
- [Vercel AI SDK — streaming custom data](https://ai-sdk.dev/docs/ai-sdk-ui/streaming-data)
- [Vercel AI SDK — createAgentUIStream](https://ai-sdk.dev/docs/reference/ai-sdk-core/create-agent-ui-stream)
- [LangChain — streaming](https://docs.langchain.com/oss/python/langchain/streaming)
- [AG-UI protocol](https://docs.ag-ui.com/)
- [MCP specification](https://modelcontextprotocol.io/)
- [A2A protocol](https://a2a-protocol.org/)
- [Agent Skills](https://agentskills.io/)
- [Android Developers](https://developer.android.com/)
- [Android AI](https://developer.android.com/ai)
- [Accessibility services](https://developer.android.com/guide/topics/ui/accessibility/service)
- [UI Automator](https://developer.android.com/training/testing/other-components/ui-automator)
- [WorkManager](https://developer.android.com/topic/libraries/architecture/workmanager)
- [Foreground services](https://developer.android.com/develop/background-work/services/foreground-services)
- [MediaProjection](https://developer.android.com/media/grow/media-projection)
- [SAF](https://developer.android.com/guide/topics/providers/document-provider)
- [LiteRT](https://ai.google.dev/edge/litert)
- [MediaPipe](https://ai.google.dev/edge/mediapipe)
- [ML Kit](https://developers.google.com/ml-kit)
- [Google ARTEMIS Android automation repo](https://github.com/google/artemis)
- [LangGraph](https://langchain-ai.github.io/langgraph/)
- [LangChain](https://docs.langchain.com/)
- [CrewAI](https://docs.crewai.com/)
- [LlamaIndex](https://docs.llamaindex.ai/)
- [Haystack](https://docs.haystack.deepset.ai/)
- [Pydantic AI](https://ai.pydantic.dev/)
- [Mastra](https://mastra.ai/docs)
- [Agno](https://docs.agno.com/)
- [Letta](https://docs.letta.com/)
- [Temporal](https://docs.temporal.io/)
- [Prefect](https://docs.prefect.io/)
- [Dagster](https://docs.dagster.io/)
- [Ray](https://docs.ray.io/)
- [LiteLLM](https://docs.litellm.ai/)
- [vLLM](https://docs.vllm.ai/)
- [Ollama](https://docs.ollama.com/)
- [llama.cpp](https://github.com/ggml-org/llama.cpp)
- [arXiv](https://arxiv.org/)
- [Google Scholar](https://scholar.google.com/)
- [OpenReview](https://openreview.net/)
- [Semantic Scholar](https://www.semanticscholar.org/)
- [Papers with Code](https://paperswithcode.com/)
- [Hugging Face Papers](https://huggingface.co/papers)
- [GitHub Trending](https://github.com/trending)
- [GitHub AI Agents topic](https://github.com/topics/ai-agents)
- [GitHub MCP topic](https://github.com/topics/mcp)
- [GitHub Multi-agent topic](https://github.com/topics/multi-agent)
- [Awesome Agent Harness](https://github.com/Gloriaameng/Awesome-Agent-Harness)
- [Awesome Agent Cortex](https://github.com/0xNyk/awesome-agent-cortex)
- [AI Agent Frameworks curated list](https://github.com/aglio-lab/ai-agent-frameworks)
- [OpenAI Developers](https://developers.openai.com/)
- [Anthropic Docs](https://docs.anthropic.com/)
- [Google AI Developers](https://ai.google.dev/)
- [Z.ai / GLM](https://z.ai/)
- [DeepSeek](https://www.deepseek.com/)
- [Qwen](https://qwen.ai/)
- [Meta AI](https://ai.meta.com/)
- [xAI](https://x.ai/)
- [Mistral](https://mistral.ai/)
- [Microsoft AI](https://microsoft.com/ai)
- [NVIDIA AI](https://developer.nvidia.com/ai)
- [Cohere](https://cohere.com/)
- [Hugging Face](https://huggingface.co/)
- [Linux kernel documentation](https://docs.kernel.org/)
- [Freedesktop](https://www.freedesktop.org/)
- [Wayland](https://wayland.freedesktop.org/)
- [X.Org](https://www.x.org/)
- [Playwright](https://playwright.dev/)
- [Selenium](https://www.selenium.dev/)
- [WebSockets](https://developer.mozilla.org/en-US/docs/Web/API/WebSockets_API)
- [Server-Sent Events](https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events)
- [WebRTC](https://webrtc.org/)
- [OpenAPI](https://www.openapis.org/)
- [JSON Schema](https://json-schema.org/)
- [IETF RFC Editor](https://www.rfc-editor.org/)

## Q. STREAMING DESIGN NOTE

A recommended normalized event envelope (illustrative; adapt to your runtime):

```json
{
  "event_id": "unique-id",
  "sequence": 42,
  "run_id": "run-id",
  "task_id": "task-id",
  "agent_id": "agent-id",
  "parent_agent_id": null,
  "step_id": "step-id",
  "timestamp": "ISO-8601",
  "provider": "provider-name",
  "model": "model-name",
  "event_type": "tool_call.arguments_delta",
  "channel": "tool",
  "visibility": "user_visible_or_private_metadata",
  "payload": {},
  "terminal": false
}
```

Recommended channels: `answer`, `status`, `activity`, `narration`, `reasoning_summary`, `tool`, `audio`, `transcript`, `media`, `source`, `usage`, `state`, `error`, `custom`. Provider adapters preserve raw events and map supported events to the normalized schema. The UI subscribes to the event stream, not directly to one provider's token format. Store event sequence and state to allow reconnect/replay; enforce permission and redaction before persistence or display.

## R. SOURCE-VERIFICATION AND LIMITATIONS

This document is intentionally broad and is a discovery backlog. Protocols, model names, feature flags, APIs, SDKs, and links may change. Some model examples from the originating discussion were user-provided names; verify their existence, official spelling, release state, and capabilities with primary sources. A source link does not mean every feature listed above is implemented by that provider. Separate vendor claims from independently measured behavior. Use a prototype and tests before adopting a capability.
