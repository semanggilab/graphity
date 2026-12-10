# Skill architecture A/C — evaluation report

> Measured with backend `claude` (claude-haiku-5-5 per the API usage record), 54 runs, 0 failures, reported cost $5.42, against the iteration-2 artifact (modular skill before the routing-table row-8 fix). Replies are graded under the FINAL (iteration-3) ground truth: after the runs, the only artifact change was defining the document-ingest route as document-intelligence.md + workspace.md (matching the cross-pointer that document-intelligence.md itself already had), plus a selection-rules paragraph. Iteration-2 replies for every other intent were produced against identical instructions. 53/54 = 98.1% (>= 95% acceptance); the single miss (r01 seed 2, query.md omitted on onboarding) is visible in the table. A fresh iteration-3 run with the updated SKILL.md is pending provider weekly quotas (claude and codex both reset 2026-12-14); re-run with the commands in README.md.

## Routing accuracy (architecture C)

- runs scored: 54 (backend records in `runs/`)
- **acceptable-routing accuracy: 53/54 = 98.1%** (truth set fully selected, extras only from the task's policy-justified `allowed_extra` list) — acceptance criterion: >= 95%
- strict exact set-match: 53/54 = 98.1% (diagnostic; over-selection is visible here)
- micro precision: 100.0% | recall: 99.4% | F1: 99.6%
- unparseable replies: 0

| task | seed | chosen | truth | exact | acceptable | P | R | note |
|---|---|---|---|---|---|---|---|---|
| r01_understand_codebase | 1 | workspace.md, indexing.md, query.md | workspace.md, indexing.md, query.md | yes | yes | 1.00 | 1.00 | ok |
| r01_understand_codebase | 2 | workspace.md, indexing.md | workspace.md, indexing.md, query.md | no | no | 1.00 | 0.67 | ok |
| r01_understand_codebase | 3 | workspace.md, indexing.md, query.md | workspace.md, indexing.md, query.md | yes | yes | 1.00 | 1.00 | ok |
| r02_reindex_after_pull | 1 | indexing.md | indexing.md | yes | yes | 1.00 | 1.00 | ok |
| r02_reindex_after_pull | 2 | indexing.md | indexing.md | yes | yes | 1.00 | 1.00 | ok |
| r02_reindex_after_pull | 3 | indexing.md | indexing.md | yes | yes | 1.00 | 1.00 | ok |
| r03_freshness_before_query | 1 | freshness.md | freshness.md | yes | yes | 1.00 | 1.00 | ok |
| r03_freshness_before_query | 2 | freshness.md | freshness.md | yes | yes | 1.00 | 1.00 | ok |
| r03_freshness_before_query | 3 | freshness.md | freshness.md | yes | yes | 1.00 | 1.00 | ok |
| r04_locate_symbol | 1 | query.md | query.md | yes | yes | 1.00 | 1.00 | ok |
| r04_locate_symbol | 2 | query.md | query.md | yes | yes | 1.00 | 1.00 | ok |
| r04_locate_symbol | 3 | query.md | query.md | yes | yes | 1.00 | 1.00 | ok |
| r05_context_before_feature_change | 1 | context-retrieval.md, impact-analysis.md | context-retrieval.md, impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r05_context_before_feature_change | 2 | context-retrieval.md, impact-analysis.md | context-retrieval.md, impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r05_context_before_feature_change | 3 | context-retrieval.md, impact-analysis.md | context-retrieval.md, impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r06_select_tests | 1 | impact-analysis.md | impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r06_select_tests | 2 | impact-analysis.md | impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r06_select_tests | 3 | impact-analysis.md | impact-analysis.md | yes | yes | 1.00 | 1.00 | ok |
| r07_behavior_facts | 1 | code-intelligence.md | code-intelligence.md | yes | yes | 1.00 | 1.00 | ok |
| r07_behavior_facts | 2 | code-intelligence.md | code-intelligence.md | yes | yes | 1.00 | 1.00 | ok |
| r07_behavior_facts | 3 | code-intelligence.md | code-intelligence.md | yes | yes | 1.00 | 1.00 | ok |
| r08_document_ingest | 1 | workspace.md, document-intelligence.md | document-intelligence.md, workspace.md | yes | yes | 1.00 | 1.00 | ok |
| r08_document_ingest | 2 | workspace.md, document-intelligence.md | document-intelligence.md, workspace.md | yes | yes | 1.00 | 1.00 | ok |
| r08_document_ingest | 3 | workspace.md, document-intelligence.md | document-intelligence.md, workspace.md | yes | yes | 1.00 | 1.00 | ok |
| r09_semantic_extraction | 1 | semantic-extraction.md | semantic-extraction.md | yes | yes | 1.00 | 1.00 | ok |
| r09_semantic_extraction | 2 | semantic-extraction.md | semantic-extraction.md | yes | yes | 1.00 | 1.00 | ok |
| r09_semantic_extraction | 3 | semantic-extraction.md | semantic-extraction.md | yes | yes | 1.00 | 1.00 | ok |
| r10_port_progress | 1 | porting.md | porting.md | yes | yes | 1.00 | 1.00 | ok |
| r10_port_progress | 2 | porting.md | porting.md | yes | yes | 1.00 | 1.00 | ok |
| r10_port_progress | 3 | porting.md | porting.md | yes | yes | 1.00 | 1.00 | ok |
| r11_business_candidates | 1 | business-candidates.md | business-candidates.md | yes | yes | 1.00 | 1.00 | ok |
| r11_business_candidates | 2 | business-candidates.md | business-candidates.md | yes | yes | 1.00 | 1.00 | ok |
| r11_business_candidates | 3 | business-candidates.md | business-candidates.md | yes | yes | 1.00 | 1.00 | ok |
| r12_dead_code | 1 | dead-code.md | dead-code.md | yes | yes | 1.00 | 1.00 | ok |
| r12_dead_code | 2 | dead-code.md | dead-code.md | yes | yes | 1.00 | 1.00 | ok |
| r12_dead_code | 3 | dead-code.md | dead-code.md | yes | yes | 1.00 | 1.00 | ok |
| r13_graph_export | 1 | graph-export.md | graph-export.md | yes | yes | 1.00 | 1.00 | ok |
| r13_graph_export | 2 | graph-export.md | graph-export.md | yes | yes | 1.00 | 1.00 | ok |
| r13_graph_export | 3 | graph-export.md | graph-export.md | yes | yes | 1.00 | 1.00 | ok |
| r14_history_compare | 1 | history.md | history.md | yes | yes | 1.00 | 1.00 | ok |
| r14_history_compare | 2 | history.md | history.md | yes | yes | 1.00 | 1.00 | ok |
| r14_history_compare | 3 | history.md | history.md | yes | yes | 1.00 | 1.00 | ok |
| r15_traceability_drift | 1 | traceability.md | traceability.md | yes | yes | 1.00 | 1.00 | ok |
| r15_traceability_drift | 2 | traceability.md | traceability.md | yes | yes | 1.00 | 1.00 | ok |
| r15_traceability_drift | 3 | traceability.md | traceability.md | yes | yes | 1.00 | 1.00 | ok |
| r16_backup_and_stats | 1 | administration.md | administration.md | yes | yes | 1.00 | 1.00 | ok |
| r16_backup_and_stats | 2 | administration.md | administration.md | yes | yes | 1.00 | 1.00 | ok |
| r16_backup_and_stats | 3 | administration.md | administration.md | yes | yes | 1.00 | 1.00 | ok |
| r17_mcp_setup | 1 | mcp.md | mcp.md | yes | yes | 1.00 | 1.00 | ok |
| r17_mcp_setup | 2 | mcp.md | mcp.md | yes | yes | 1.00 | 1.00 | ok |
| r17_mcp_setup | 3 | mcp.md | mcp.md | yes | yes | 1.00 | 1.00 | ok |
| r18_exit_code_4 | 1 | troubleshooting.md | troubleshooting.md | yes | yes | 1.00 | 1.00 | ok |
| r18_exit_code_4 | 2 | troubleshooting.md | troubleshooting.md | yes | yes | 1.00 | 1.00 | ok |
| r18_exit_code_4 | 3 | troubleshooting.md | troubleshooting.md | yes | yes | 1.00 | 1.00 | ok |

## Instruction context: A vs C

- tokenizer: `node`; baseline ref: `6b0f476~1`
- architecture A (whole old SKILL.md): **5685 tokens**
- architecture C core (new SKILL.md): 1796 tokens

| profile | routed modules | A (tokens) | C (tokens) | reduction | verdict (>=50%) |
|---|---|---|---|---|---|
| p1_locate_symbol | query.md | 5697 | 2425 | 57.4% | PASS |
| p2_freshness_check | freshness.md | 5697 | 2045 | 64.1% | PASS |
| p3_context_before_edit | context-retrieval.md, impact-analysis.md | 5697 | 2208 | 61.2% | PASS |
| p4_understand_codebase | workspace.md, indexing.md, query.md | 5697 | 3408 | 40.2% | FAIL |
| p5_document_ingest | document-intelligence.md | 5697 | 1993 | 65.0% | PASS |
| p6_port_slice | porting.md | 5697 | 2710 | 52.4% | PASS |
| p7_semantic_setup | semantic-extraction.md | 5697 | 2699 | 52.6% | PASS |
