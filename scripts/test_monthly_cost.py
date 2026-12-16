"""Synthetic inputs for the calculator contract. These are not load results."""

from copy import deepcopy
from dataclasses import replace
from decimal import Decimal
from fractions import Fraction
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from monthly_cost import (
    BASE, FORMER_PEAK, PEAK, EvidenceError, billable_units, cash_month_budget,
    costs, evaluate, monthly_usage, validate,
)


REVISION = "a" * 40
RUN_ID = "123"


def synthetic_stage(scenario, *, priced_host=False):
    submissions = []
    for variant, redacted, expired in ((0, 0, 0), (1, 11, 0), (2, 9, 9)):
        for size in (1_000_000, 1_100_000):
            submissions.append({
                "variant": variant, "archive_bytes": size,
                "api_request_body_bytes": 1200, "api_response_body_bytes": 1200,
                "frames": {"available": 45 - redacted - expired, "redacted": redacted,
                           "expired": expired, "uploaded_webp_bytes": 600_000,
                           "omitted_redacted_source_webp_bytes": redacted * 1000,
                           "omitted_expired_source_webp_bytes": expired * 1000},
            })
    owners = scenario.streams
    relation = {"table_including_toast": 4096, "indexes": 4096, "total": 8192}
    tree = {"peak_rss_bytes": 50_000_000, "cpu_sec": 5, "average_cpu_cores": 1,
            "peak_sampled_cpu_cores": 2, "max_open_files": "1024 524288"}
    names = ["axum", "next", "postgres", "object_store", "generator"]
    if priced_host:
        names.append("public_edge_proxy")
    series = [{
        "elapsed_us": i * 200_000,
        "host": {"cpu_ticks_active": i * 40, "interfaces": {"lo": [i * 1000] * 2, "eth0": [0, 0]},
                 "block_devices": {"sda": [i * 500, i * 100]},
                 "memory_total_bytes": scenario.ram_gb * 10**9},
        "trees": {"generator": {"cpu_ticks": 5}},
    } for i in range(1, 4)]
    return {
        "pass": True, "errors": {"count": 0},
        "scale": {"enrolled_devices": 15488, "peak_concurrent_devices": 1530,
                  "paced_rounds": 10, "burst_rounds": 2, "backlog_chunks_per_device": 4,
                  "backlog_device_percent": 10, "links_per_backlog_chunk": 30,
                  "seeded_buckets": 6_600_000, "paced_interval_ms": scenario.interval_ms},
        "ingest_ms": {"p95": 25, "requests": 15940, "expected_paced_including_backlog": 15940,
                      "burst_requests": 3060, "expected_burst": 3060,
                      "request_body_bytes": 30_000_000, "response_body_bytes": 12_000_000},
        "server_rss_mb": {"peak": 140},
        "postgres_ms": {"max_connections": 16},
        "postgres_bytes": {"buckets": 6_600_000},
        "mixed": {
            "pass": True,
            "settings": {
                "revision": REVISION, "fixture_smoke": False, "object_store": "S3-compatible",
                "public_origin": "Axum", "page_visits_per_sec": scenario.page_rate,
                "owner_sse_connections": owners, "proxy": {"separate_public_edge": priced_host},
                "versions": {"os": "linux", "web_build": "Next.js standalone",
                             "run_id": None if priced_host else RUN_ID,
                             "logical_cpu_count": scenario.cores if priced_host else 4,
                             "cpu_model": scenario.cpu if priced_host else "fixture runner"},
            },
            "web": {"pass": True, "errors": [], "scheduled_visits": 30, "elapsed_sec": 15,
                    "pages": {kind: {"requests": 10, "response_body_bytes": 25000}
                              for kind in ("landing", "dashboard", "public_profile")},
                    "assets": {"requests": 60, "response_body_bytes": 80_000}},
            "sse": {"errors": [], "connections": owners * 2, "reconnects": owners,
                    "refresh_events": owners * 3, "keepalive_events": 0, "connected_us": owners * 10**7,
                    "sse_response_body_bytes": owners * 60, "snapshot_response_body_bytes": owners * 9000,
                    "subscribers": [{"snapshot_responses": 3, "connections": 2, "reconnects": 1,
                                     "refresh_events": 3, "keepalive_events": 0, "connected_us": 10**7}
                                    for _ in range(owners)]},
            "submissions": {
                "pass": True, "errors": [], "archives": submissions, "object_count": 6,
                "object_bytes": 6_300_000, "object_operations_by_method": {"PUT": 6, "GET": 6},
                "frame_slots_per_archive": 45, "windows_per_archive": 30,
                "variant_order": ["all_available", "owner_redactions", "owner_redactions_and_expired"],
            },
            "postgres": {
                "database_bytes": 10**10, "settings_value_and_unit": {"max_connections": ["100", None]},
                "relation_bytes": {name: dict(relation) for name in (
                    "bundles", "submission_frames", "submission_audits", "triage_decisions",
                )} | {name: {"table_including_toast": 1_500_000_000, "indexes": 500_000_000,
                             "total": 2_000_000_000} for name in (
                    "work_buckets", "activity_rollups", "timeline_marks", "anchors",
                )},
            },
            "resources": {
                "full_host_counters": True, "series": series, "cpu_ticks_per_second": 100,
                "interface_value_order": ["rx_bytes", "tx_bytes"],
                "block_value_order": ["sectors_read", "sectors_written"], "block_sector_bytes": 512,
                "process_trees": dict.fromkeys(names, tree),
                "combined_axum_next": {"peak_concurrent_rss_bytes": 110_000_000, "cpu_sec": 10,
                                       "average_cpu_cores": 2, "peak_sampled_cpu_cores": 2},
                "host_excluding_generator_estimate": {"peak_used_memory_bytes": 350_000_000,
                                                      "average_cpu_cores": 2},
            },
        },
    }


def usage_for(stage, scenario):
    return monthly_usage(stage, validate(stage, scenario, REVISION, RUN_ID), scenario)


def target_usage(scenario):
    stage = synthetic_stage(scenario, priced_host=True)
    return monthly_usage(stage, validate(stage, scenario, REVISION), scenario)


def synthetic_deployment(scenario):
    return {"sku": scenario.sku, "region": "FSN1", "raid_1_usable_bytes": scenario.raid_gb * 10**9,
            "uplink_bits_per_second": 10**9}


class MonthlyCostTest(unittest.TestCase):
    def test_unrounded_cash_month_boundaries(self):
        for scenario in (BASE, PEAK):
            usage = usage_for(synthetic_stage(scenario), scenario)
            prices, _ = costs(scenario, usage, 0)
            cash = cash_month_budget(scenario, prices)
            for delta in ("-0.01", "-0.000001", "0", "0.000001", "0.01"):
                with self.subTest(cap=scenario.cap, delta=delta):
                    extra = cash["binding_headroom_usd"] + Fraction(delta)
                    at_boundary = dict(prices, email=prices["email"] + extra)
                    result = cash_month_budget(scenario, at_boundary)
                    self.assertEqual(result["binding_headroom_usd"], -Fraction(delta))
                    self.assertEqual(result["pass"], Fraction(delta) <= 0)
                    self.assertLess(result["total_usd"], scenario.cap)

    def test_cash_month_pays_full_setup_and_domain_in_every_price_variant(self):
        usage = usage_for(synthetic_stage(BASE), BASE)
        prices, _ = costs(BASE, usage, 0)
        result = cash_month_budget(BASE, prices)
        other = sum(prices.values()) - sum(prices[line] for line in ("host", "setup", "domain"))
        self.assertEqual(result["setup_usd"], Fraction("56.84"))
        self.assertEqual(result["annual_domain_usd"], Fraction("11.17"))
        for variant, host in (("hetzner_eur", "171.68"), ("hetzner_eur_19_pct_vat", "204.2992"),
                              ("hetzner_usd", "178"), ("hetzner_usd_19_pct_vat", "211.82")):
            with self.subTest(variant=variant):
                bill = other + Fraction("11.17") + Fraction(host)
                self.assertEqual(result["variants_usd"][variant], bill)
                self.assertEqual(result["variants_usd_exact"][variant], str(bill))

    def test_cash_gate_counts_r2_reserve_without_double_counting_measured_charges(self):
        usage = usage_for(synthetic_stage(PEAK), PEAK)
        prices, _ = costs(PEAK, usage, 0)
        prices.update(archives=Fraction(8), backup=Fraction(9), r2_operations=Fraction(2))
        result = cash_month_budget(PEAK, prices)
        measured_cash = result["variants_usd"][result["binding_variant"]]
        self.assertEqual(result["r2_reserve_increment_usd"], 11)
        self.assertEqual(result["binding_total_usd"], measured_cash + 11)
        self.assertFalse(cash_month_budget(replace(PEAK, cap=measured_cash), prices)["pass"])
        self.assertTrue(cash_month_budget(replace(PEAK, cap=measured_cash + 11), prices)["pass"])

        prices["backup"] = Fraction(24)
        self.assertEqual(cash_month_budget(PEAK, prices)["r2_reserve_increment_usd"], 0)

    def test_former_peak_price_fails_even_with_capacity_and_amortized_price_pass(self):
        usage = usage_for(synthetic_stage(PEAK), PEAK)
        db = usage_for(synthetic_stage(BASE), BASE)["postgres"]["month_12_bytes"]
        result = evaluate(FORMER_PEAK, usage, db, target_usage(FORMER_PEAK), synthetic_deployment(FORMER_PEAK))
        self.assertTrue(result["capacity"]["pass"])
        self.assertTrue(result["amortized_price_pass"])
        self.assertGreater(result["cash_month"]["total_usd"], 500)
        self.assertFalse(result["price_pass"])
        self.assertFalse(result["pass"])

    def test_provider_rounding_and_free_allowance_once(self):
        self.assertEqual(billable_units(10_000_000, 10**6, 10), 0)
        self.assertEqual(billable_units(10_000_001, 10**6, 10), 1)
        self.assertEqual(billable_units(Fraction("10.000000000000000001"), 1, 10), 1)
        lines, r2 = costs(BASE, {"stored_archive_gb": 8, "archive_class_a": 1_000_000,
                                 "archive_class_b": 10_000_000}, Fraction(GB := 10**9) / 2)
        self.assertEqual(r2["combined_r2_storage_gb"], 15)
        self.assertEqual(lines["archives"], 0)
        self.assertEqual(lines["backup"], 5 * Fraction("0.0185"))
        self.assertEqual(lines["r2_operations"], Fraction("4.86"))
        self.assertEqual(r2["backup_restore_bytes_per_month"], GB / 2)

    def test_reconciliation_and_scenario_quantities(self):
        base_usage = usage_for(synthetic_stage(BASE), BASE)
        db = base_usage["postgres"]["month_12_bytes"]
        base = evaluate(BASE, base_usage, db)
        peak_usage = usage_for(synthetic_stage(PEAK), PEAK)
        peak = evaluate(PEAK, peak_usage, db)
        self.assertEqual(base["step_4_total_usd"], Fraction("167.95"))
        self.assertEqual(peak["step_4_total_usd"], Fraction("450.28"))
        self.assertEqual(peak["step_4_headroom_usd"], Fraction("49.72"))
        self.assertEqual(peak_usage["submissions"], 3 * base_usage["submissions"])
        self.assertEqual(peak["r2"]["retained_backup_gb"], 2 * base["r2"]["retained_backup_gb"])
        self.assertEqual(base_usage["archive"]["hours_per_archive"], 1)
        self.assertEqual(base_usage["archive"]["archive_bytes"], 1_050_000)
        self.assertEqual(base_usage["step_4_assumed_retained_archive_gb"], Fraction("92.928"))
        self.assertGreater(base_usage["postgres"]["frame_index_month_12_bytes"], 0)
        self.assertEqual(base_usage["web"]["visits"], 432_000)
        self.assertEqual(peak_usage["web"]["visits"], 1_728_000)
        self.assertEqual(base_usage["web"]["reconnects"], 2880)
        self.assertEqual(base_usage["web"]["sse_requests"], 529920)
        self.assertEqual(peak["monthly_delta_usd"], sum(line["delta_usd"] for line in peak["lines"].values()))
        self.assertFalse(base["pass"])  # calculations from runner evidence only

    def test_missing_invalid_or_failed_measurements_are_refused(self):
        for change, error in (
            (lambda r: r.pop("mixed"), "missing mixed.pass"),
            (lambda r: r["mixed"]["sse"].pop("connected_us"), "missing connected_us"),
            (lambda r: r["mixed"]["sse"].update(connected_us=1), "inconsistent SSE connected_us"),
            (lambda r: r["mixed"]["submissions"].update(object_bytes=None), "invalid object_bytes"),
            (lambda r: r["mixed"]["postgres"]["relation_bytes"].pop("submission_frames"), "missing submission_frames"),
            (lambda r: r["mixed"]["resources"].update(series=[]), "missing synchronized samples"),
            (lambda r: r["mixed"]["settings"].update(fixture_smoke=True), "smoke report"),
            (lambda r: r["mixed"]["settings"]["versions"].update(run_id="456"), "wrong GitHub run"),
            (lambda r: r.update({"pass": False}), "failed pass"),
            (lambda r: r["errors"].update(count=False), "invalid errors.count"),
            (lambda r: r["ingest_ms"].update(requests=1, expected_paced_including_backlog=1),
             "incomplete ingest requests"),
            (lambda r: r["ingest_ms"].update(p95=50), "ingest p95"),
            (lambda r: r["server_rss_mb"].update(peak=512), "Axum RSS"),
        ):
            with self.subTest(error=error):
                stage = synthetic_stage(BASE)
                change(stage)
                with self.assertRaisesRegex(EvidenceError, error):
                    usage_for(stage, BASE)

    def test_cpu_usage_accepts_fractional_observations(self):
        stage = synthetic_stage(BASE)
        resources = stage["mixed"]["resources"]
        resources["combined_axum_next"].update(cpu_sec=Decimal("0.8"),
                                               average_cpu_cores=Decimal("0.3529058"),
                                               peak_sampled_cpu_cores=Decimal("0.75"))
        resources["host_excluding_generator_estimate"]["average_cpu_cores"] = Decimal("0.65")
        usage = usage_for(stage, BASE)["host_demand"]
        self.assertEqual(usage["synchronized_axum_next_cpu_seconds"], Fraction("0.8"))
        self.assertEqual(usage["synchronized_axum_next_average_cpu_cores"], Fraction("0.3529058"))
        self.assertEqual(usage["synchronized_axum_next_peak_cpu_cores"], Fraction("0.75"))
        self.assertEqual(usage["host_excluding_generator_average_cpu_cores"], Fraction("0.65"))
        resources["combined_axum_next"]["average_cpu_cores"] = 0
        self.assertEqual(usage_for(stage, BASE)["host_demand"]["synchronized_axum_next_average_cpu_cores"], 0)
        resources["combined_axum_next"]["average_cpu_cores"] = Decimal("-0.01")
        with self.assertRaisesRegex(EvidenceError, "invalid average_cpu_cores"):
            usage_for(stage, BASE)

    def test_projection_only_keeps_other_stage_checks(self):
        for change, error in (
            (lambda r: r["ingest_ms"].update(p95=49), "failed pass without an ingest latency failure"),
            (lambda r: r.update({"pass": True}), "ingest p95"),
            (lambda r: r["errors"].update(count=1), "ingest errors"),
            (lambda r: r["mixed"].update({"pass": False}), "failed mixed.pass"),
            (lambda r: r["ingest_ms"].update(requests=1), "incomplete ingest requests"),
            (lambda r: r["server_rss_mb"].update(peak=512), "Axum RSS"),
        ):
            with self.subTest(error=error):
                stage = synthetic_stage(PEAK)
                stage["pass"] = False
                stage["ingest_ms"]["p95"] = 50
                change(stage)
                with self.assertRaisesRegex(EvidenceError, error):
                    validate(stage, PEAK, REVISION, RUN_ID, projection_only=True)

    def test_capacity_failure_prevents_a_cost_pass(self):
        usage = usage_for(synthetic_stage(BASE), BASE)
        db = usage["postgres"]["month_12_bytes"]
        target = target_usage(BASE)
        deployment = synthetic_deployment(BASE)
        self.assertTrue(evaluate(BASE, usage, db, target, deployment)["pass"])
        self.assertFalse(evaluate(BASE, usage, db, target)["pass"])
        wrong_sku = dict(deployment, sku="AX102-1")
        self.assertFalse(evaluate(BASE, usage, db, target, wrong_sku)["pass"])
        small_volume = dict(deployment, raid_1_usable_bytes=10**9)
        self.assertFalse(evaluate(BASE, usage, db, target, small_volume)["capacity"]["checks"]["disk_space"])
        for reason, modified, database, backup_basis in (
            ("cpu", ("host_demand", "synchronized_axum_next_peak_cpu_cores", 9), db, db),
            ("memory", ("host_demand", "host_excluding_generator_peak_memory_bytes", 65 * 10**9), db, db),
            ("disk_space", None, Fraction(512 * 10**9), Fraction(512 * 10**9)),
            ("network", None, db, Fraction(2 * 10**12)),
            ("db_connections", ("postgres", "postgres_max_connections", 16), db, db),
            ("priced_host_proxy_and_mixed_disk_io_measured", ("host_demand", "separate_public_edge", False), db, db),
        ):
            with self.subTest(reason=reason):
                candidate = deepcopy(target)
                overloaded = deepcopy(usage)
                overloaded["postgres"]["month_12_bytes"] = database
                if modified:
                    group, field, value = modified
                    candidate[group][field] = value
                result = evaluate(BASE, overloaded, backup_basis, candidate, deployment)
                self.assertFalse(result["capacity"]["checks"][reason])
                self.assertFalse(result["pass"])

    def test_calculated_totals_use_exact_caps_and_break_even(self):
        usage = usage_for(synthetic_stage(BASE), BASE)
        db = usage["postgres"]["month_12_bytes"]
        for scenario in (BASE, PEAK):
            with self.subTest(cap=scenario.cap):
                measured = usage_for(synthetic_stage(scenario), scenario)
                target = target_usage(scenario)
                deployment = synthetic_deployment(scenario)
                result = evaluate(scenario, measured, db, target, deployment)
                cash = result["cash_month"]
                total = Fraction(cash["binding_total_usd_exact"])
                self.assertTrue(evaluate(replace(scenario, cap=total), measured, db, target, deployment)["pass"])
                over = evaluate(replace(scenario, cap=total - Fraction("0.000001")), measured, db, target, deployment)
                self.assertTrue(over["amortized_price_pass"])
                self.assertFalse(over["price_pass"])
                self.assertFalse(over["pass"])
                max_gb = result["frame_web_sse_break_even"][0]["max_retained_archive_gb"]
                at_limit = dict(measured, stored_archive_gb=max_gb)
                self.assertTrue(evaluate(scenario, at_limit, db, target)["price_pass"])
                above_limit = dict(measured, stored_archive_gb=max_gb + Fraction(1, 10**9))
                self.assertFalse(evaluate(scenario, above_limit, db, target)["price_pass"])

    def test_cli_reports_unverified_capacity_and_refuses_missing_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, peak = Path(tmp) / "base.json", Path(tmp) / "peak.json"
            base.write_text(json.dumps(synthetic_stage(BASE)))
            peak.write_text(json.dumps(synthetic_stage(PEAK)))
            command = [sys.executable, str(Path(__file__).with_name("monthly_cost.py")),
                       "--revision", REVISION, "--run-url", f"https://github.com/rubixnet/bounty/actions/runs/{RUN_ID}",
                       "--base", str(base), "--peak", str(peak)]
            completed = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 1, completed.stderr)
            result = json.loads(completed.stdout)
            self.assertIn("monthly_usd_exact", result["peak"])
            self.assertTrue(result["peak"]["cash_month"]["pass"])
            self.assertFalse(result["peak"]["pass"])
            self.assertTrue(result["former_peak_ax102_1"]["amortized_price_pass"])
            self.assertFalse(result["former_peak_ax102_1"]["cash_month"]["pass"])
            for name, scenario in (("base", BASE), ("peak", PEAK)):
                path = Path(tmp) / f"{name}-host.json"
                path.write_text(json.dumps(synthetic_stage(scenario, priced_host=True)))
                command.extend([f"--{name}-host-report", str(path)])
                details = dict(synthetic_deployment(scenario), report_sha256=sha256(path.read_bytes()).hexdigest())
                deployment = Path(tmp) / f"{name}-deployment.json"
                deployment.write_text(json.dumps(details))
                command.extend([f"--{name}-deployment", str(deployment)])
            completed = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            deployment.write_text(json.dumps(dict(details, report_sha256="0" * 64)))
            completed = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 2, completed.stderr)
            self.assertIn("peak-deployment.json", completed.stderr)
            base.unlink()
            completed = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 2, completed.stderr)
            self.assertEqual(completed.stdout, "")
            self.assertIn("base.json", completed.stderr)

    def test_cli_projects_failed_latency_stage_with_nonzero_exit(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, peak = Path(tmp) / "base.json", Path(tmp) / "peak.json"
            base.write_text(json.dumps(synthetic_stage(BASE)))
            peak_stage = synthetic_stage(PEAK)
            peak_stage["pass"] = False
            peak_stage["ingest_ms"]["p95"] = 866.717
            peak.write_text(json.dumps(peak_stage))
            command = [sys.executable, str(Path(__file__).with_name("monthly_cost.py")),
                       "--revision", REVISION, "--run-url", f"https://github.com/rubixnet/bounty/actions/runs/{RUN_ID}",
                       "--base", str(base), "--peak", str(peak)]
            strict = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(strict.returncode, 2, strict.stderr)
            self.assertEqual(strict.stdout, "")
            self.assertIn("failed pass", strict.stderr)

            command.append("--projection-only")
            completed = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 1, completed.stderr)
            result = json.loads(completed.stdout)
            self.assertTrue(result["projection_only"])
            self.assertTrue(result["base"]["stage"]["pass"])
            self.assertFalse(result["peak"]["stage"]["pass"])
            self.assertEqual(result["peak"]["stage"]["ingest_p95_ms"], "866.717")
            self.assertEqual(result["peak"]["report_sha256"], sha256(peak.read_bytes()).hexdigest())
            self.assertTrue(result["peak"]["price_pass"])
            self.assertFalse(result["peak"]["pass"])
            self.assertGreater(Decimal(result["peak"]["cash_month"]["binding_headroom_usd"]), 0)

            completed = subprocess.run(command + ["--peak-host-report", str(peak)],
                                       capture_output=True, text=True, check=False)
            self.assertEqual(completed.returncode, 2, completed.stderr)
            self.assertIn("projection-only mode", completed.stderr)


if __name__ == "__main__":
    unittest.main()
