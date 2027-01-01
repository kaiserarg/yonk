Yonk would have removed 213 of 598 conflicted files (35.6%) over 1989 merges in 20 repos; 45 of 272 (16.5%) in TS/JS, Python and Go files.

| Repo | Language | Merges | Git conflicts | Yonk conflicts | Removed | Git conflicts (code) | Removed (code) | Removed % (code) | Added (code) | Clean merges refused | Caught breaks | Clean, differs from human | Skipped | Time (s) |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| [nestjs/nest](https://github.com/nestjs/nest) | typescript | 100 | 87 | 84 | 6 | 27 | 6 | 22.2% | 0 | 0 | 3 | 1 of 1 | 0 | 66 |
| [webpack/webpack](https://github.com/webpack/webpack) | javascript | 100 | 3 | 3 | 0 | 2 | 0 | 0% | 0 | 0 | 0 | 0 of 0 | 0 | 66 |
| [expressjs/express](https://github.com/expressjs/express) | javascript | 100 | 344 | 183 | 163 | 175 | 21 | 12% | 1 | 1 | 1 | 16 of 32 | 0 | 28 |
| [socketio/socket.io](https://github.com/socketio/socket.io) | typescript | 89 | 14 | 7 | 7 | 6 | 2 | 33.3% | 0 | 0 | 0 | 2 of 6 | 11 | 6 |
| [typeorm/typeorm](https://github.com/typeorm/typeorm) | typescript | 100 | 5 | 0 | 5 | 1 | 1 | 100% | 0 | 0 | 0 | 3 of 5 | 0 | 19 |
| [chartjs/Chart.js](https://github.com/chartjs/Chart.js) | javascript | 100 | 4 | 2 | 2 | 3 | 2 | 66.6% | 0 | 0 | 0 | 2 of 2 | 0 | 4 |
| [mochajs/mocha](https://github.com/mochajs/mocha) | javascript | 100 | 38 | 35 | 3 | 23 | 0 | 0% | 0 | 0 | 0 | 0 of 3 | 0 | 3 |
| [pallets/flask](https://github.com/pallets/flask) | python | 100 | 49 | 37 | 12 | 8 | 2 | 25% | 0 | 0 | 0 | 0 of 0 | 0 | 7 |
| [psf/requests](https://github.com/psf/requests) | python | 100 | 1 | 0 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 0 of 1 | 0 | 6 |
| [pytest-dev/pytest](https://github.com/pytest-dev/pytest) | python | 100 | 4 | 2 | 2 | 4 | 2 | 50% | 0 | 0 | 0 | 0 of 1 | 0 | 14 |
| [numpy/numpy](https://github.com/numpy/numpy) | python | 100 | 7 | 7 | 1 | 1 | 1 | 100% | 0 | 1 | 0 | 0 of 1 | 0 | 181 |
| [matplotlib/matplotlib](https://github.com/matplotlib/matplotlib) | python | 100 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 56 |
| [ipython/ipython](https://github.com/ipython/ipython) | python | 100 | 4 | 3 | 1 | 3 | 1 | 33.3% | 0 | 0 | 0 | 1 of 1 | 0 | 17 |
| [pallets/click](https://github.com/pallets/click) | python | 100 | 15 | 11 | 4 | 3 | 1 | 33.3% | 0 | 0 | 0 | 0 of 2 | 0 | 6 |
| [prometheus/prometheus](https://github.com/prometheus/prometheus) | go | 100 | 22 | 17 | 5 | 14 | 4 | 28.5% | 0 | 0 | 0 | 0 of 0 | 0 | 75 |
| [etcd-io/etcd](https://github.com/etcd-io/etcd) | go | 100 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 19 |
| [hashicorp/terraform](https://github.com/hashicorp/terraform) | go | 100 | 1 | 0 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 1 | 0 | 50 |
| [containerd/containerd](https://github.com/containerd/containerd) | go | 100 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 61 |
| [helm/helm](https://github.com/helm/helm) | go | 100 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 13 |
| [docker/compose](https://github.com/docker/compose) | go | 100 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 4 |
| **Total (20 of 20 repos)** | | 1989 | 598 | 391 | 213 | 272 | 45 | 16.5% | 1 | 2 | 4 | 26 of 56 | 11 | 702 |

Human resolution: 120 of 213 conflicts Yonk removed match exactly, 3 more ignoring whitespace, 90 differ (false clean candidates): 14 order only, 42 human-only edits, 34 content.
