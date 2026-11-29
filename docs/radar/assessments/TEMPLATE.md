# Capability assessment template

One file per capability under `docs/radar/assessments/`, named `<capability>.md`. Adapted from the radar master §J for this repo: the fields Astrid can measure locally are mandatory; the rest may be marked UNKNOWN — never guessed (radar § Operating principles: distinguish research claims, vendor claims, independent benchmarks, and locally measured results).

```
**Capability:**
**Category:**              # one of radar A.1–A.25 (see docs/radar/decisions.md)
**Discovery timestamp:**
**Source links:**          # primary sources only; every link must have been opened
**Evidence type:**         # Official documentation / paper / repo / benchmark / FIRSTHAND TEST

**Description:**
**Problem addressed:**
**Mechanism:**
**Architecture:**
**API/interface:**
**Platform support:**      # Linux TUI / Android app / both / neither — be exact
**Model requirement:**
**Local/cloud/hybrid:**
**Dependencies:**          # new crates/libraries; a new dependency is a decision by itself
**License:**
**Maturity:**              # Research / prototype / beta / production
**Security/trust:**        # risk class under the existing ladder (Safe/Medium/High/External)
**Performance:**           # locally measured numbers only, or UNKNOWN
**Cost:**
**Limitations:**
**Novelty:**
**Existing implementation overlap:**   # check the 15 builtins + MCP adapters + plugins first
**Linux relevance:**
**Android relevance:**
**Cross-device relevance:**
**Loop-transform relevance:**          # execution graph / prompt / inference / weights — pick one (radar §A.4)
**Integration complexity:** # Low / Medium / High / Architectural
**Priority:**               # P0 / P1 / P2 / P3 / P4 (radar §M)
**Decision:**               # Integrate / Prototype / Benchmark / Research / Defer / Reject
**Implementation proposal:**
**Tests and benchmark:**    # the exact tests that will prove it (a feature without a test is not a feature)
**Rollback plan:**
**Notes:**
```

Rules:
1. A capability enters the codebase only through the discovery pipeline (radar §L), and its registry entry (`astrid-core::registry`) must be updated in the same commit as the code.
2. "Decision: Integrate" requires the Tests field to name executable tests that exist in the same commit.
3. Rejected/Deferred capabilities keep their assessment files — the decision record is the point.
4. Statuses in `docs/radar/decisions.md` change only when an assessment file or the audit justifies the change.
