# Findex and Semble on 120 issue titles (2026-12-25)

| | hit@1 | hit@3 | hit@5 | hit@10 | MRR |
|---|---:|---:|---:|---:|---:|
| Findex, with model | 0.525 | 0.767 | 0.850 | 0.942 | 0.667 |
| Findex, no model | 0.442 | 0.725 | 0.842 | 0.950 | 0.610 |
| Semble 0.9.2 | 0.483 | 0.717 | 0.825 | 0.900 | 0.626 |

The model's margins over Semble are within chance at 120 tasks. Without the model, Findex is behind on hit@1, clearly
so on the 65 older issues (-0.139 [-0.262, -0.015]). Both sets were scored with earlier Findex versions, and the odd-numbered
older issues were read while developing. No shipped weight was fitted on them.
`../20261225-issue-regression/` compares the previous Findex (5a074e6, `findex-baseline-context`) with this one:
`loc-*` without the model, `locm-*` with it.
