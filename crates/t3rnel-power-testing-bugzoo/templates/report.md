# Power Testing Report: {{ run_name }}

- **Run:** `{{ run_id }}`
- **State:** {{ run_state }}
- **Cycles:** {{ cycles }}
- **Generated:** {{ generated_at }}
- **Verdict:** **{{ verdict }}**

## Summary

| Metric | Value |
|---|---|
| Total findings | {{ summary.total_findings }} |
| Confirmed | {{ summary.confirmed }} |
| Reproduced | {{ summary.reproduced }} |
| Flaky | {{ summary.flaky }} |
{% for row in severity_rows.iter() %}
| Severity {{ row }} | |
{% endfor %}

## Claim coverage

| Verdict | Count |
|---|---|
| Verified | {{ claims.verified }} |
| Violated | {{ claims.violated }} |
| Untestable | {{ claims.untestable }} |
| Not yet tested | {{ claims.not_yet_tested }} |
| **Coverage** | **{{ coverage_pct }}%** |

{% if gate.present %}
## Gate

**{% if gate.passed %}PASS{% else %}FAIL{% endif %}**

{% for r in gate.reasons.iter() %}- {{ r }}
{% endfor %}
{% endif %}

## Findings ({{ findings.len() }})

{% for f in findings.iter() %}
### [{{ f.severity|upper }}] {{ f.title }}

{{ f.description }}

- **Status:** {{ f.status }}
- **Source:** {{ f.source }}
{% if !f.module.is_empty() %}- **Module:** {{ f.module }}
{% endif %}{% if !f.owner_hint.is_empty() %}- **Owner hint:** {{ f.owner_hint }}
{% endif %}{% if !f.judge_line.is_empty() %}- **Judge reproduced:** {{ f.judge_line }}
{% endif %}
{% if !f.repro.is_empty() %}
**Steps to reproduce:**
{% for s in f.repro.iter() %}{{ loop.index }}. {{ s }}
{% endfor %}{% endif %}
---
{% endfor %}
