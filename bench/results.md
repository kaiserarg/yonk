Yonk would have removed 328 of 849 conflicted files (38.6%) over 5988 merges in 20 repos; 50 of 339 (14.7%) in TS/JS, Python and Go files.

| Repo | Language | Merges | Git conflicts | Yonk conflicts | Removed | Git conflicts (code) | Removed (code) | Removed % (code) | Added (code) | Clean merges refused | Caught breaks | Clean, differs from human | Skipped | Time (s) |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| [nestjs/nest](https://github.com/nestjs/nest) | typescript | 300 | 128 | 65 | 66 | 27 | 8 | 29.6% | 0 | 0 | 3 | 3 of 57 | 0 | 452 |
| [webpack/webpack](https://github.com/webpack/webpack) | javascript | 300 | 7 | 7 | 0 | 6 | 0 | 0% | 0 | 0 | 0 | 0 of 0 | 0 | 658 |
| [expressjs/express](https://github.com/expressjs/express) | javascript | 300 | 350 | 189 | 162 | 176 | 21 | 11.9% | 0 | 0 | 1 | 15 of 32 | 0 | 61 |
| [socketio/socket.io](https://github.com/socketio/socket.io) | typescript | 289 | 36 | 26 | 10 | 9 | 3 | 33.3% | 0 | 0 | 0 | 3 of 8 | 11 | 26 |
| [typeorm/typeorm](https://github.com/typeorm/typeorm) | typescript | 300 | 27 | 10 | 17 | 4 | 1 | 25% | 0 | 0 | 0 | 11 of 15 | 0 | 185 |
| [chartjs/Chart.js](https://github.com/chartjs/Chart.js) | javascript | 300 | 47 | 44 | 3 | 25 | 1 | 4% | 0 | 0 | 0 | 0 of 1 | 0 | 30 |
| [mochajs/mocha](https://github.com/mochajs/mocha) | javascript | 300 | 44 | 39 | 5 | 25 | 0 | 0% | 0 | 0 | 0 | 1 of 5 | 0 | 19 |
| [pallets/flask](https://github.com/pallets/flask) | python | 300 | 78 | 59 | 19 | 14 | 1 | 7.1% | 0 | 0 | 0 | 1 of 1 | 0 | 25 |
| [psf/requests](https://github.com/psf/requests) | python | 300 | 8 | 6 | 2 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 2 | 0 | 24 |
| [pytest-dev/pytest](https://github.com/pytest-dev/pytest) | python | 300 | 5 | 2 | 3 | 5 | 3 | 60% | 0 | 0 | 0 | 0 of 2 | 0 | 53 |
| [numpy/numpy](https://github.com/numpy/numpy) | python | 300 | 10 | 8 | 2 | 3 | 2 | 66.6% | 0 | 0 | 0 | 0 of 2 | 0 | 341 |
| [matplotlib/matplotlib](https://github.com/matplotlib/matplotlib) | python | 299 | 12 | 6 | 6 | 3 | 0 | 0% | 0 | 0 | 0 | 0 of 0 | 1 | 211 |
| [ipython/ipython](https://github.com/ipython/ipython) | python | 300 | 11 | 10 | 1 | 9 | 1 | 11.1% | 0 | 0 | 0 | 1 of 1 | 0 | 49 |
| [pallets/click](https://github.com/pallets/click) | python | 300 | 42 | 21 | 21 | 4 | 2 | 50% | 0 | 0 | 0 | 4 of 18 | 0 | 24 |
| [prometheus/prometheus](https://github.com/prometheus/prometheus) | go | 300 | 34 | 28 | 6 | 22 | 3 | 13.6% | 0 | 0 | 0 | 0 of 1 | 0 | 116 |
| [etcd-io/etcd](https://github.com/etcd-io/etcd) | go | 300 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 76 |
| [hashicorp/terraform](https://github.com/hashicorp/terraform) | go | 300 | 2 | 1 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 1 | 0 | 199 |
| [containerd/containerd](https://github.com/containerd/containerd) | go | 300 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 221 |
| [helm/helm](https://github.com/helm/helm) | go | 300 | 5 | 3 | 2 | 5 | 2 | 40% | 0 | 0 | 0 | 1 of 2 | 0 | 59 |
| [docker/compose](https://github.com/docker/compose) | go | 300 | 3 | 1 | 2 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 16 |
| **Total (20 of 20 repos)** | | 5988 | 849 | 525 | 328 | 339 | 50 | 14.7% | 0 | 0 | 4 | 42 of 148 | 12 | 2845 |

Human resolution: 211 of 328 conflicts Yonk removed match exactly, 6 more ignoring whitespace, 111 differ (false clean candidates): 18 order only, 45 human-only edits, 48 content.

Why code files stay conflicted (`--why`): 293 files, 122 real (a side deleted what the other changed), 166 fixable: same_entity_both_sides 126, delete_vs_change 73, delete_vs_edit 49, toplevel_region 38, caught_break 4, crossfile_kept 1, other 1, parse_error 1.
