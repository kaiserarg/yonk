Yonk would have removed 284 of 849 conflicted files (33.4%) over 5989 merges in 20 repos; 61 of 339 (17.9%) in TS/JS, Python and Go files.

| Repo | Language | Merges | Git conflicts | Yonk conflicts | Removed | Git conflicts (code) | Removed (code) | Removed % (code) | Added (code) | Clean merges refused | Caught breaks | Clean, differs from human | Skipped | Time (s) |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| [nestjs/nest](https://github.com/nestjs/nest) | typescript | 300 | 128 | 121 | 10 | 27 | 7 | 25.9% | 0 | 0 | 3 | 2 of 2 | 0 | 55 |
| [webpack/webpack](https://github.com/webpack/webpack) | javascript | 300 | 7 | 7 | 0 | 6 | 0 | 0% | 0 | 0 | 0 | 0 of 0 | 0 | 178 |
| [expressjs/express](https://github.com/expressjs/express) | javascript | 300 | 350 | 190 | 161 | 176 | 20 | 11.3% | 0 | 0 | 1 | 15 of 32 | 0 | 30 |
| [socketio/socket.io](https://github.com/socketio/socket.io) | typescript | 289 | 36 | 27 | 9 | 9 | 2 | 22.2% | 0 | 0 | 0 | 3 of 8 | 11 | 12 |
| [typeorm/typeorm](https://github.com/typeorm/typeorm) | typescript | 300 | 27 | 10 | 17 | 4 | 1 | 25% | 0 | 0 | 0 | 11 of 15 | 0 | 58 |
| [chartjs/Chart.js](https://github.com/chartjs/Chart.js) | javascript | 300 | 47 | 42 | 5 | 25 | 3 | 12% | 0 | 0 | 0 | 2 of 3 | 0 | 11 |
| [mochajs/mocha](https://github.com/mochajs/mocha) | javascript | 300 | 44 | 39 | 5 | 25 | 0 | 0% | 0 | 0 | 0 | 1 of 5 | 0 | 8 |
| [pallets/flask](https://github.com/pallets/flask) | python | 300 | 78 | 54 | 24 | 14 | 6 | 42.8% | 0 | 0 | 0 | 1 of 2 | 0 | 15 |
| [psf/requests](https://github.com/psf/requests) | python | 300 | 8 | 6 | 2 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 2 | 0 | 12 |
| [pytest-dev/pytest](https://github.com/pytest-dev/pytest) | python | 300 | 5 | 2 | 3 | 5 | 3 | 60% | 0 | 0 | 0 | 0 of 2 | 0 | 28 |
| [numpy/numpy](https://github.com/numpy/numpy) | python | 300 | 10 | 8 | 2 | 3 | 2 | 66.6% | 0 | 0 | 0 | 0 of 2 | 0 | 250 |
| [matplotlib/matplotlib](https://github.com/matplotlib/matplotlib) | python | 300 | 12 | 6 | 6 | 3 | 0 | 0% | 0 | 0 | 0 | 0 of 0 | 0 | 160 |
| [ipython/ipython](https://github.com/ipython/ipython) | python | 300 | 11 | 9 | 2 | 9 | 2 | 22.2% | 0 | 0 | 0 | 2 of 2 | 0 | 40 |
| [pallets/click](https://github.com/pallets/click) | python | 300 | 42 | 21 | 21 | 4 | 2 | 50% | 0 | 0 | 0 | 4 of 18 | 0 | 15 |
| [prometheus/prometheus](https://github.com/prometheus/prometheus) | go | 300 | 34 | 22 | 12 | 22 | 9 | 40.9% | 0 | 0 | 0 | 0 of 1 | 0 | 99 |
| [etcd-io/etcd](https://github.com/etcd-io/etcd) | go | 300 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 53 |
| [hashicorp/terraform](https://github.com/hashicorp/terraform) | go | 300 | 2 | 1 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 1 | 0 | 158 |
| [containerd/containerd](https://github.com/containerd/containerd) | go | 300 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 200 |
| [helm/helm](https://github.com/helm/helm) | go | 300 | 5 | 3 | 2 | 5 | 2 | 40% | 0 | 0 | 0 | 1 of 2 | 0 | 45 |
| [docker/compose](https://github.com/docker/compose) | go | 300 | 3 | 1 | 2 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 12 |
| **Total (20 of 20 repos)** | | 5989 | 849 | 569 | 284 | 339 | 61 | 17.9% | 0 | 0 | 4 | 44 of 97 | 11 | 1441 |

Human resolution: 165 of 284 conflicts Yonk removed match exactly, 8 more ignoring whitespace, 111 differ (false clean candidates): 18 order only, 46 human-only edits, 47 content.

Why code files stay conflicted (`--why`): 282 files, 118 real (a side deleted what the other changed), 159 fixable: same_entity_both_sides 121, delete_vs_change 73, delete_vs_edit 45, toplevel_region 37, caught_break 4, crossfile_kept 1, parse_error 1.
