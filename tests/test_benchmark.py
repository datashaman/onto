"""Deterministic release thresholds, independent of machine speed."""
from copy import deepcopy
import unittest

from benchmark import compare


def report():
    return dict(platform="Linux", peak_rss_kib=100, cpu="test", postgres="test", seed="test", budgets={"rows": 1000},
                normalized_policy_sha256="test", binary_sha256="test", smoke=False, rows_per_tenant=10000,
                runs=[dict(workload=op, concurrency=c, run=i, errors={}, samples_ms=[100]*200,
                           p50_ms=100, p95_ms=100, p99_ms=100, success_per_second=100)
                      for op in ("get", "ordered", "aggregate", "reviewed")
                      for c in (1, 8) for i in (1, 2, 3)])


class PerformanceTests(unittest.TestCase):
    def test_medians_and_strict_limits(self):
        for latency, rate, flag in ((120, 85, False), (121, 85, True), (120, 84, True)):
            candidate = report()
            for row in candidate["runs"][:2]:
                row.update(samples_ms=[latency]*200, p50_ms=latency, p95_ms=latency,
                           p99_ms=latency, success_per_second=rate)
            results = compare(report(), candidate)
            self.assertEqual([(r["workload"], r["concurrency"]) for r in results if r["investigate"]],
                             [("get", 1)] if flag else [])

    def test_incomparable(self):
        base = report()
        for mismatch in (dict(smoke=True), dict(peak_rss_kib=0), dict(seed="other"), dict(budgets={}), dict(runs=base["runs"][:-1])):
            with self.assertRaises(ValueError):
                compare(base, base | mismatch)
        for change in (dict(run=2), dict(errors={"timeout": 1}), dict(samples_ms=[]),
                       dict(success_per_second=float("nan")), dict(p95_ms=50)):
            candidate = deepcopy(base)
            candidate["runs"][0].update(change)
            with self.assertRaises(ValueError):
                compare(base, candidate)
