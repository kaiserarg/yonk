"""The simulation against cases worked out by hand from the engine's rules."""

import unittest
from pathlib import Path

import sim

HERE = Path(__file__).parent


def log(result):
    return [(int(t), kind, prs) for t, kind, prs in result.log]


class OneRunAtOnce(unittest.TestCase):
    def test_good_prs_one_by_one(self):
        r = sim.simulate([0, 0, 0], set(), max_batch=1)
        self.assertEqual((r.runs, r.landed, r.ejected), (3, {0: 1, 1: 2, 2: 3}, {}))

    def test_a_lone_failure_runs_again_then_main_is_tested(self):
        r = sim.simulate([0], {0}, max_batch=8)
        self.assertEqual(log(r), [(0, "batch", (0,)), (1, "retry", (0,)), (2, "main", (0,))])
        self.assertEqual((r.runs, r.ejected, r.landed), (3, {0: 3}, {}))

    def test_without_retries(self):
        r = sim.simulate([0], {0}, max_batch=8, retries=0)
        self.assertEqual((r.runs, r.ejected), (2, {0: 2}))

    def test_main_is_tested_once_until_it_moves(self):
        self.assertEqual(sim.simulate([0, 0], {0, 1}, max_batch=1).runs, 3 + 2)
        # A landing between them makes a new main.
        self.assertEqual(sim.simulate([0, 0, 0], {0, 2}, max_batch=1).runs, 3 + 1 + 3)

    def test_a_failing_batch_splits_in_two_and_the_halves_run_in_order(self):
        r = sim.simulate([0] * 8, {4}, max_batch=8)
        self.assertEqual(
            [(kind, prs) for _, kind, prs in r.log],
            [
                ("batch", (0, 1, 2, 3, 4, 5, 6, 7)),
                ("batch", (0, 1, 2, 3)),
                ("batch", (4, 5, 6, 7)),
                ("batch", (4, 5)),
                ("batch", (4,)),
                ("retry", (4,)),
                ("main", (4,)),
                ("batch", (5,)),
                ("batch", (6, 7)),
            ],
        )
        self.assertEqual(r.landed, {0: 2, 1: 2, 2: 2, 3: 2, 5: 8, 6: 9, 7: 9})
        self.assertEqual(r.ejected, {4: 7})

    def test_an_odd_batch_splits_with_the_smaller_half_first(self):
        r = sim.simulate([0] * 3, {2}, max_batch=8)
        self.assertEqual(
            [prs for _, _, prs in r.log],
            [(0, 1, 2), (0,), (1, 2), (1,), (2,), (2,), (2,)],
        )

    def test_a_pr_that_arrives_during_a_split_waits_for_the_halves(self):
        r = sim.simulate([0, 0, 0.5], {1}, max_batch=8)
        self.assertEqual(
            [prs for _, _, prs in r.log], [(0, 1), (0,), (1,), (1,), (1,), (2,)]
        )
        self.assertEqual(r.landed, {0: 2, 2: 6})

    def test_a_batch_does_not_wait_to_fill(self):
        r = sim.simulate([0, 0.25, 0.5], set(), max_batch=8)
        self.assertEqual([prs for _, _, prs in r.log], [(0,), (1, 2)])
        self.assertEqual(r.landed, {0: 1, 1: 2, 2: 2})


class SeveralRunsAtOnce(unittest.TestCase):
    def test_good_batches_land_together(self):
        r = sim.simulate([0, 0, 0], set(), max_batch=1, parallel=2)
        self.assertEqual((r.runs, r.peak, r.landed), (3, 2, {0: 1, 1: 1, 2: 2}))

    def test_a_failed_first_batch_throws_away_what_was_built_on_it(self):
        # t0: #0 and #0+#1. t1: both fail and, each a lone PR, run again.
        # t2: #0 fails for good, the run on top is cancelled, main is tested.
        # t3: #0 is sent back and #1 runs on main alone.
        r = sim.simulate([0, 0], {0}, max_batch=1, parallel=2)
        self.assertEqual(
            log(r),
            [
                (0, "batch", (0,)),
                (0, "batch", (1,)),
                (1, "retry", (0,)),
                (1, "retry", (1,)),
                (2, "main", (0,)),
                (3, "batch", (1,)),
            ],
        )
        self.assertEqual((r.ejected, r.landed), ({0: 3}, {1: 4}))

    def test_a_failure_behind_a_batch_that_lands(self):
        # t1: #0 lands; #1 runs again, and so does #2, built on it.
        r = sim.simulate([0, 0, 0], {1}, max_batch=1, parallel=3)
        self.assertEqual((r.runs, r.landed, r.ejected), (3 + 2 + 1 + 1, {0: 1, 2: 4}, {1: 3}))

    def test_a_split_is_tested_with_one_half_on_the_other(self):
        # t0: (0,1) and (2,3). t1: the first lands, the second splits, and its
        # halves run at once.
        r = sim.simulate([0] * 4, {2}, max_batch=2, parallel=2)
        self.assertEqual(log(r)[:4], [(0, "batch", (0, 1)), (0, "batch", (2, 3)),
                                      (1, "batch", (2,)), (1, "batch", (3,))])
        self.assertEqual((r.runs, r.landed, r.ejected), (8, {0: 1, 1: 1, 3: 5}, {2: 4}))

    def test_no_broken_pr_lands_and_every_pr_ends_one_way(self):
        for seed in range(5):
            arrivals, broken = sim.workload(seed, 15, 2.0, prs=200)
            for batch in sim.BATCHES:
                for parallel in sim.PARALLEL:
                    r = sim.simulate(arrivals, broken, batch, parallel)
                    self.assertEqual(set(r.ejected), broken)
                    self.assertEqual(set(r.landed), set(range(200)) - broken)
                    self.assertLessEqual(r.peak, parallel)


class Measures(unittest.TestCase):
    def test_the_seed_fixes_the_prs(self):
        self.assertEqual(sim.workload(3, 10, 2.0, 50), sim.workload(3, 10, 2.0, 50))
        self.assertNotEqual(sim.workload(3, 10, 2.0, 50), sim.workload(4, 10, 2.0, 50))

    def test_percentile_is_the_nearest_rank(self):
        values = list(range(1, 11))
        self.assertEqual((sim.percentile(values, 50), sim.percentile(values, 90)), (5, 9))
        self.assertEqual(sim.percentile([7], 90), 7)

    def test_best_takes_the_fewest_runs_near_the_lowest_wait(self):
        cells = {
            (1, 8): sim.Cell(2.0, 1, 10.0, False),
            (2, 4): sim.Cell(1.5, 2, 10.9, False),
            (4, 2): sim.Cell(1.2, 3, 20.0, False),
            (8, 1): sim.Cell(0.5, 4, 5.0, True),
        }
        self.assertEqual(sim.best(cells), (2, 4))
        self.assertEqual(sim.cheapest(cells), (4, 2))

    def test_the_readme_has_what_the_simulation_gives(self):
        c = sim.measure(10, 2.0, max_batch=2, parallel=4)
        cell = f"{c.runs:.2f} / {c.p50:.1f} / {c.p90:.1f}"
        self.assertIn(cell, (HERE / "README.md").read_text())


if __name__ == "__main__":
    unittest.main()
