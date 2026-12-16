#!/usr/bin/env python3
"""Price the Ticket 27 reports. See docs/step-6-cost.md for the input contract."""

import argparse
from collections import Counter
from dataclasses import dataclass, replace
from decimal import Decimal, localcontext
from fractions import Fraction
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import sys


MAU = 15_488
LOGGED_HOURS = 109_759
MONTHS = 12
DAYS = 30
ACTIVE_SECONDS = DAYS * 2 * 3_600
GB = 10**9
INGEST_P95_LIMIT_MS = 50
EUR_USD = Fraction("1.16")
HETZNER_VAT = Fraction("0.19")
R2_STORAGE = Fraction("0.0185")
R2_HISTORICAL = Fraction("0.015")
IPV4_EUR = Fraction("1.70")
IPV4_USD = Fraction("1.90")
DOMAIN_ANNUAL_USD = Fraction("11.17")
PAGE_KINDS = ("landing", "dashboard", "public_profile")
WORK_RELATIONS = ("work_buckets", "activity_rollups", "anchors", "timeline_marks")
SUBMISSION_RELATIONS = ("bundles", "submission_audits", "submission_frames", "triage_decisions")
LINES = (
    "host", "setup", "local_postgres", "archives", "backup", "r2_operations",
    "jev", "bandwidth", "proxy_tls", "domain", "email",
)


@dataclass(frozen=True)
class Scenario:
    interval_ms: int
    page_rate: int
    streams: int
    participation_pct: int
    backup_multiple: int
    jev: int
    email_usd: int
    cap: int
    sku: str
    cpu: str
    cores: int
    ram_gb: int
    raid_gb: int
    monthly_eur: str
    setup_eur: int
    monthly_usd_excluding_ip: str
    setup_usd: int
    old_usd: tuple[str, ...]
    r2_reserve_usd: int


BASE = Scenario(
    7650, 2, 24, 10, 1, 40, 0, 300, "AX42-1", "8700GE", 8, 64, 512, "97.30", 49,
    "117.10", 59,
    ("114.84", "4.74", "0", "1.24", "6.20", "0", "40", "0", "0", "0.93", "0"),
    r2_reserve_usd=15,
)
PEAK = replace(
    BASE, interval_ms=2000, page_rate=8, streams=96, participation_pct=30,
    backup_multiple=2, jev=100, email_usd=20, cap=500, r2_reserve_usd=30,
    old_usd=("300.44", "12.47", "0", "4.03", "12.41", "0", "100", "0", "0", "0.93", "20"),
)
FORMER_PEAK = replace(
    PEAK, sku="AX102-1", cpu="7950X3D", cores=16, ram_gb=128, raid_gb=1920,
    monthly_eur="257.30", setup_eur=129, monthly_usd_excluding_ip="302.10", setup_usd=149,
)


class EvidenceError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise EvidenceError(message)


def at(data, path):
    for field in path.split("."):
        require(isinstance(data, dict) and field in data, f"missing {path}")
        data = data[field]
    return data


def quantity(data, path, minimum=1, *, whole=True):
    value = at(data, path)
    types = (int,) if whole else (int, Decimal)
    require(
        type(value) in types and (not isinstance(value, Decimal) or value.is_finite())
        and value >= minimum, f"invalid {path}",
    )
    return value if whole else Fraction(value)


def read_report(path):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "duplicate JSON field")
        return result

    def invalid_number(value):
        raise EvidenceError(f"invalid JSON number {value}")

    try:
        raw = path.read_bytes()
        data = json.loads(raw, parse_float=Decimal, parse_constant=invalid_number, object_pairs_hook=unique)
        return data, sha256(raw).hexdigest()
    except (OSError, ValueError) as error:
        raise EvidenceError(f"{path}: {error}") from error


def validate(report, scenario, revision, run_id=None, *, projection_only=False):
    stage_pass = at(report, "pass")
    require(stage_pass is True or (projection_only and stage_pass is False), "failed pass")
    for field in ("mixed.pass", "mixed.web.pass", "mixed.submissions.pass",
                  "mixed.resources.full_host_counters"):
        require(at(report, field) is True, f"failed {field}")
    for field in ("mixed.web.errors", "mixed.sse.errors", "mixed.submissions.errors"):
        require(at(report, field) == [], f"failed {field}")
    require(quantity(report, "errors.count", 0) == 0, "ingest errors")
    ingest_pass = quantity(report, "ingest_ms.p95", 0, whole=False) < INGEST_P95_LIMIT_MS
    require(ingest_pass or (projection_only and stage_pass is False), "ingest p95 meets or exceeds 50 ms")
    require(stage_pass is ingest_pass, "failed pass without an ingest latency failure")
    require(quantity(report, "server_rss_mb.peak", whole=False) < 512, "Axum RSS meets or exceeds 512 MiB")
    require(quantity(report, "scale.enrolled_devices") == MAU, "wrong fixture scale")
    require(quantity(report, "scale.peak_concurrent_devices") == 1530, "wrong peak device count")
    require(quantity(report, "scale.seeded_buckets") >= 6_600_000, "fixture dataset is too small")
    require(quantity(report, "scale.paced_interval_ms") == scenario.interval_ms, "wrong ladder stage")
    for field, expected in (("paced_rounds", 10), ("burst_rounds", 2),
                            ("backlog_chunks_per_device", 4), ("backlog_device_percent", 10),
                            ("links_per_backlog_chunk", 30)):
        require(quantity(report, f"scale.{field}") == expected, f"wrong {field}")
    # A device gets backlog when its zero-based index modulo 100 is below 10.
    # There are 160 such devices among the first 1,530, with four requests each.
    for count, field, expected in (("requests", "expected_paced_including_backlog", 15_940),
                                   ("burst_requests", "expected_burst", 3060)):
        require(quantity(report, f"ingest_ms.{count}") == quantity(report, f"ingest_ms.{field}") == expected,
                f"incomplete ingest {count}")
    mixed = at(report, "mixed")
    settings = at(mixed, "settings")
    require(at(settings, "revision") == revision, "wrong build revision")
    require(at(settings, "fixture_smoke") is False, "smoke report cannot price the workload")
    require(at(settings, "object_store") == "S3-compatible", "missing compatible object store")
    require(at(settings, "versions.os") == "linux", "full host measurements require Linux")
    require(at(settings, "versions.web_build") == "Next.js standalone", "wrong web build")
    require(at(settings, "public_origin") == "Axum", "wrong origin topology")
    require(quantity(settings, "page_visits_per_sec") == scenario.page_rate, "wrong page rate")
    require(quantity(settings, "owner_sse_connections") == scenario.streams, "wrong SSE concurrency")
    if run_id is not None:
        require(at(settings, "versions.run_id") == run_id, "wrong GitHub run")
    return mixed


def submission_usage(submissions):
    entries = at(submissions, "archives")
    require(isinstance(entries, list) and len(entries) == 6, "expected six verified Audit Bundles")
    require(at(submissions, "variant_order") == [
        "all_available", "owner_redactions", "owner_redactions_and_expired",
    ], "unexpected Frame mix")
    require(Counter(quantity(row, "variant", 0) for row in entries) == {0: 2, 1: 2, 2: 2},
            "incomplete Frame mix")
    require(quantity(submissions, "object_count") == len(entries), "incomplete object count")
    ops = at(submissions, "object_operations_by_method")
    require(isinstance(ops, dict) and set(ops) == {"PUT", "GET"}, "unexpected S3 operation mix")
    for method in ("PUT", "GET"):
        require(quantity(ops, method) == len(entries), f"incomplete S3 {method} count")
    slots = quantity(submissions, "frame_slots_per_archive")
    windows = quantity(submissions, "windows_per_archive")
    require((slots, windows) == (45, 30), "unexpected Frames or Sealed Windows per archive")
    fields = ("available", "redacted", "expired", "uploaded_webp_bytes",
              "omitted_redacted_source_webp_bytes", "omitted_expired_source_webp_bytes")
    sizes = []
    variants = []
    for variant in range(3):
        group = [row for row in entries if row["variant"] == variant]
        counts = {field: sum(quantity(row, f"frames.{field}", 0) for row in group)
                  for field in fields}
        for row in group:
            present, redacted, expired, pixels, omitted_redacted, omitted_expired = (
                quantity(row, f"frames.{field}", 0) for field in fields
            )
            require(
                present > 0 and present + redacted + expired == slots and pixels > 0
                and (redacted > 0) == (omitted_redacted > 0) == (variant >= 1)
                and (expired > 0) == (omitted_expired > 0) == (variant == 2),
                "inconsistent Frame counts or bytes",
            )
        group_sizes = [quantity(row, "archive_bytes") for row in group]
        sizes.extend(group_sizes)
        variants.append({"compressed_bytes": group_sizes,
                         "mean_frame_metrics": {k: Fraction(v, 2) for k, v in counts.items()}})
    require(sum(sizes) == quantity(submissions, "object_bytes"), "archive and physical bytes differ")
    return {
        "variants": dict(zip(submissions["variant_order"], variants)),
        "archive_bytes": Fraction(sum(sizes), len(entries)),
        "archive_count": len(entries),
        "frames_per_archive": slots,
        "redacted_share": Fraction(sum(v["mean_frame_metrics"]["redacted"] for v in variants), 3 * slots),
        "expired_share": Fraction(sum(v["mean_frame_metrics"]["expired"] for v in variants), 3 * slots),
        "hours_per_archive": Fraction(windows * 120, 3600),
        "put_per_archive": Fraction(ops["PUT"], len(entries)),
        "get_per_archive": Fraction(ops["GET"], len(entries)),
        "api_bytes_per_archive": Fraction(sum(
            quantity(row, "api_request_body_bytes") + quantity(row, "api_response_body_bytes")
            for row in entries
        ), len(entries)),
    }


def postgres_usage(report, mixed, archives, monthly_submissions):
    db = at(mixed, "postgres")
    relations = at(db, "relation_bytes")

    def relation_size(names):
        result = {}
        for name in names:
            table = quantity(relations, f"{name}.table_including_toast")
            indexes = quantity(relations, f"{name}.indexes")
            total = quantity(relations, f"{name}.total")
            require(table + indexes == total, f"inconsistent Postgres bytes for {name}")
            result[name] = {"table": table, "indexes": indexes, "total": total}
        return result

    work = relation_size(WORK_RELATIONS)
    submission = relation_size(SUBMISSION_RELATIONS)
    database = quantity(db, "database_bytes")
    work_bytes = sum(item["total"] for item in work.values())
    submission_bytes = sum(item["total"] for item in submission.values())
    residual = database - work_bytes - submission_bytes
    require(residual >= 0, "relation sizes exceed database size")
    buckets = quantity(report, "postgres_bytes.buckets")
    require(buckets >= quantity(report, "scale.seeded_buckets"), "fewer Work Buckets than seeded")
    work_per_bucket = Fraction(work_bytes, buckets)
    # Charge every submission table's allocated pages per archive, including
    # its initial page overhead. Keep the unallocated remainder as one fixture.
    submission_per_archive = Fraction(submission_bytes, archives)
    frame_index_per_archive = Fraction(submission["submission_frames"]["indexes"], archives)
    retained = monthly_submissions * MONTHS
    max_connections = at(db, "settings_value_and_unit.max_connections")
    require(isinstance(max_connections, list) and len(max_connections) == 2
            and max_connections[1] is None
            and isinstance(max_connections[0], str) and re.fullmatch(r"[0-9]+", max_connections[0])
            and int(max_connections[0]) > 0, "invalid Postgres max_connections")
    return {
        "measured_database_bytes": database, "work_relations": work, "submission_relations": submission,
        "measured_work_buckets": buckets, "monthly_work_buckets": LOGGED_HOURS * 60,
        "work_bytes_per_bucket": work_per_bucket, "submission_bytes_per_archive": submission_per_archive,
        "frame_index_bytes_per_archive": frame_index_per_archive,
        "frame_index_month_12_bytes": retained * frame_index_per_archive,
        "other_fixture_bytes": residual,
        "month_12_bytes": residual + LOGGED_HOURS * 60 * MONTHS * work_per_bucket
        + retained * submission_per_archive,
        "axum_pool_limit": quantity(report, "postgres_ms.max_connections"),
        "postgres_max_connections": int(max_connections[0]),
    }


def web_usage(mixed, scenario):
    web = at(mixed, "web")
    sse = at(mixed, "sse")
    pages = {kind: quantity(web, f"pages.{kind}.requests") for kind in PAGE_KINDS}
    visits = sum(pages.values())
    require(visits == quantity(web, "scheduled_visits"), "incomplete page visits")
    require(max(pages.values()) - min(pages.values()) <= 1, "wrong measured page mix")
    page_bytes = {kind: Fraction(quantity(web, f"pages.{kind}.response_body_bytes"), pages[kind])
                  for kind in PAGE_KINDS}
    asset_requests = Fraction(quantity(web, "assets.requests"), visits)
    asset_bytes = Fraction(quantity(web, "assets.response_body_bytes"), visits)
    connections = quantity(sse, "connections")
    reconnects = quantity(sse, "reconnects")
    owners = at(sse, "subscribers")
    require(isinstance(owners, list) and len(owners) == scenario.streams
            and connections == 2 * scenario.streams and reconnects == scenario.streams,
            "incomplete owner SSE connections")
    for owner in owners:
        require(quantity(owner, "connections") == 2 and quantity(owner, "reconnects") == 1
                and quantity(owner, "snapshot_responses") == 3
                and quantity(owner, "refresh_events") >= 3, "incomplete owner SSE subscriber")
    snapshots = sum(owner["snapshot_responses"] for owner in owners)
    refresh = quantity(sse, "refresh_events")
    keepalive = quantity(sse, "keepalive_events", 0)
    for field in ("refresh_events", "keepalive_events", "connected_us"):
        require(quantity(sse, field, 0) == sum(quantity(owner, field, 0) for owner in owners),
                f"inconsistent SSE {field}")
    observed_connected_seconds = Fraction(quantity(sse, "connected_us"), 10**6)
    require(all(quantity(owner, "connected_us") > 0 for owner in owners), "missing owner connected time")
    live_refresh_rate = (refresh - connections) / observed_connected_seconds
    body_bytes_per_event = Fraction(quantity(sse, "sse_response_body_bytes"), refresh + keepalive)
    bytes_per_snapshot = Fraction(quantity(sse, "snapshot_response_body_bytes"), snapshots)
    visit_count = scenario.page_rate * ACTIVE_SECONDS
    stream_seconds = scenario.streams * ACTIVE_SECONDS
    # A 30-minute viewing session opens once and reconnects once.
    sessions = Fraction(stream_seconds, 1800)
    stream_requests = 2 * sessions
    live_refreshes = live_refresh_rate * stream_seconds
    total_refreshes = stream_requests + live_refreshes
    # Price the larger of the observed keepalive rate and one every 15 sec.
    keepalive_rate = max(keepalive / observed_connected_seconds, Fraction(1, 15))
    events = total_refreshes + keepalive_rate * stream_seconds
    web_seconds = quantity(web, "elapsed_sec", whole=False)
    return {
        "visits": visit_count, "visits_by_page": {kind: Fraction(visit_count, 3) for kind in PAGE_KINDS},
        "observed_visits_by_page": pages, "observed_web_seconds": web_seconds,
        "observed_visits_per_second": visits / web_seconds,
        "assumed_visits_per_second": scenario.page_rate,
        "html_body_bytes_per_visit": page_bytes, "asset_requests_per_visit": asset_requests,
        "asset_bytes_per_visit": asset_bytes, "page_requests": visit_count * (1 + asset_requests),
        "page_body_bytes": visit_count * (sum(page_bytes.values()) / 3 + asset_bytes),
        "observed_sse_connected_seconds": observed_connected_seconds, "observed_reconnects": reconnects,
        "assumed_concurrent_streams": scenario.streams, "stream_seconds": stream_seconds,
        "initial_opens": sessions, "reconnects": sessions, "stream_requests": stream_requests,
        "live_refreshes_per_stream_sec": live_refresh_rate, "keepalives_per_stream_sec": keepalive_rate,
        "events": events, "body_bytes_per_event": body_bytes_per_event,
        "snapshot_requests": total_refreshes, "body_bytes_per_snapshot": bytes_per_snapshot,
        "sse_requests": stream_requests + total_refreshes,
        "sse_body_bytes": events * body_bytes_per_event + total_refreshes * bytes_per_snapshot,
    }


def host_demand(mixed):
    resources = at(mixed, "resources")
    trees = at(resources, "process_trees")
    samples = at(resources, "series")
    require(isinstance(samples, list) and len(samples) >= 3, "missing synchronized samples")
    require(isinstance(trees, dict), "invalid process tree summary")
    memory_total = min(quantity(sample, "host.memory_total_bytes") for sample in samples)
    ticks_per_second = quantity(resources, "cpu_ticks_per_second")
    host_peak_cpu = disk_peak = nic_peak = loopback_peak = Fraction(0)
    require(at(resources, "interface_value_order") == ["rx_bytes", "tx_bytes"], "unknown NIC units")
    require(at(resources, "block_value_order") == ["sectors_read", "sectors_written"], "unknown disk units")
    sector_bytes = quantity(resources, "block_sector_bytes")
    for previous, current in zip(samples, samples[1:]):
        elapsed_us = quantity(current, "elapsed_us") - quantity(previous, "elapsed_us", 0)
        require(elapsed_us > 0, "non-increasing resource sample times")
        elapsed = Fraction(elapsed_us, 10**6)
        active = quantity(current, "host.cpu_ticks_active") - quantity(previous, "host.cpu_ticks_active")
        require(active >= 0, "host CPU counter regressed")
        generator = quantity(current, "trees.generator.cpu_ticks", 0)
        host_peak_cpu = max(host_peak_cpu, Fraction(max(0, active - generator), ticks_per_second) / elapsed)
        for path in ("host.interfaces", "host.block_devices"):
            before, after = at(previous, path), at(current, path)
            require(isinstance(before, dict) and before and isinstance(after, dict) and before.keys() == after.keys(),
                    f"missing or changing {path} counters")
            for name, values in after.items():
                old = before[name]
                require(isinstance(values, list) and isinstance(old, list) and len(values) == len(old) == 2
                        and all(type(n) is int and n >= 0 for n in values + old),
                        f"invalid {path} counters")
                deltas = [new - saved for new, saved in zip(values, old)]
                require(min(deltas) >= 0, f"regressing {path} counters")
                if path == "host.block_devices":
                    disk_peak = max(disk_peak, sum(deltas) * sector_bytes / elapsed)
                elif name == "lo":
                    loopback_peak = max(loopback_peak, max(deltas) * 8 / elapsed)
                else:
                    nic_peak = max(nic_peak, max(deltas) * 8 / elapsed)
    combined = at(resources, "combined_axum_next")
    host = at(resources, "host_excluding_generator_estimate")
    process_metrics = {
        name: {
            "peak_rss_bytes": quantity(trees, f"{name}.peak_rss_bytes"),
            "cpu_seconds": quantity(trees, f"{name}.cpu_sec", 0, whole=False),
            "average_cpu_cores": quantity(trees, f"{name}.average_cpu_cores", 0, whole=False),
            "peak_cpu_cores": quantity(trees, f"{name}.peak_sampled_cpu_cores", 0, whole=False),
            "open_file_limits": at(trees, f"{name}.max_open_files"),
        }
        for name in trees if name != "generator"
    }
    for name in ("axum", "next", "postgres", "object_store"):
        require(name in process_metrics, f"missing {name} resource tree")
    require(loopback_peak > 0 and disk_peak > 0, "missing loopback or disk activity")
    return {
        "cpu_model": at(mixed, "settings.versions.cpu_model"),
        "separate_public_edge": at(mixed, "settings.proxy.separate_public_edge"),
        "observed_host_memory_bytes": memory_total,
        "observed_logical_cpu_count": quantity(mixed, "settings.versions.logical_cpu_count"),
        "synchronized_axum_next_peak_rss_bytes": quantity(combined, "peak_concurrent_rss_bytes"),
        "synchronized_axum_next_cpu_seconds": quantity(combined, "cpu_sec", 0, whole=False),
        "synchronized_axum_next_average_cpu_cores": quantity(combined, "average_cpu_cores", 0, whole=False),
        "synchronized_axum_next_peak_cpu_cores": quantity(combined, "peak_sampled_cpu_cores", 0, whole=False),
        "host_excluding_generator_average_cpu_cores": quantity(host, "average_cpu_cores", 0, whole=False),
        "host_excluding_generator_peak_cpu_cores": host_peak_cpu,
        "host_excluding_generator_peak_memory_bytes": quantity(host, "peak_used_memory_bytes"),
        "largest_device_sampled_disk_bytes_per_second": disk_peak,
        "peak_nic_bits_per_second_per_direction": nic_peak,
        "peak_loopback_bits_per_second_per_direction": loopback_peak,
        "process_trees": process_metrics,
    }


def monthly_usage(report, mixed, scenario):
    submissions = Fraction(MAU * scenario.participation_pct, 100)
    archive = submission_usage(at(mixed, "submissions"))
    db = postgres_usage(report, mixed, archive["archive_count"], submissions)
    web = web_usage(mixed, scenario)
    heartbeats = LOGGED_HOURS * 30
    bytes_per_heartbeat = Fraction(
        quantity(report, "ingest_ms.request_body_bytes") + quantity(report, "ingest_ms.response_body_bytes"),
        quantity(report, "ingest_ms.requests") + quantity(report, "ingest_ms.burst_requests"),
    )
    # One presigned PUT and one verification GET are measured. Budget one
    # additional reader GET per submission. The archive upload and reader
    # download bypass the priced host, while verification downloads to it.
    return {
        "submissions": submissions,
        "submitted_hours_per_month": submissions * archive["hours_per_archive"],
        "retained_objects": submissions * MONTHS,
        "step_4_assumed_archive_bytes": 5_000_000,
        "step_4_assumed_retained_archive_gb": submissions * MONTHS * 5_000_000 / GB,
        "stored_archive_gb": submissions * MONTHS * archive["archive_bytes"] / GB,
        "archive_class_a": submissions * archive["put_per_archive"],
        "archive_class_b": submissions * (archive["get_per_archive"] + 1),
        "r2_archive_egress_bytes": submissions * archive["archive_bytes"] * (archive["get_per_archive"] + 1),
        "r2_archive_ingress_bytes": submissions * archive["archive_bytes"] * archive["put_per_archive"],
        "archive": archive, "postgres": db, "web": web, "host_demand": host_demand(mixed),
        "heartbeats": heartbeats, "ingest_bytes_per_heartbeat": bytes_per_heartbeat,
        "submission_api_requests": submissions * 3,
        "emails_per_month": math.ceil(submissions),
        "emails_on_busiest_day": math.ceil(submissions / DAYS),
        "non_web_body_bytes": heartbeats * bytes_per_heartbeat
        + submissions * (archive["api_bytes_per_archive"] + archive["archive_bytes"] * archive["get_per_archive"]),
    }


def billable_units(usage, unit, free_units):
    return max(0, math.ceil(Fraction(usage) / unit) - free_units)


def costs(scenario, usage, backup_dump_bytes, *, archive_scale=1, rate=R2_STORAGE, host_tax=0):
    backup_dump_bytes = Fraction(backup_dump_bytes)
    archive_gb = usage["stored_archive_gb"] * archive_scale
    # Month-12 high-water storage priced as a full billing month. Bill the
    # combined account once and allocate the resulting charge to the lines.
    backup_gb = backup_dump_bytes * 14 / GB
    archive_storage = billable_units(archive_gb, 1, 10) * rate
    combined_storage = billable_units(archive_gb + backup_gb, 1, 10) * rate
    backup_class_a = DAYS * (2 + math.ceil(backup_dump_bytes / 100_000_000))
    backup_class_b = 2 * math.ceil(backup_dump_bytes / 100_000_000)
    class_a = usage["archive_class_a"] + backup_class_a
    class_b = usage["archive_class_b"] + backup_class_b
    operations_cost = (billable_units(class_a, 10**6, 1) * Fraction("4.50")
                       + billable_units(class_b, 10**6, 10) * Fraction("0.36"))
    prices = dict(zip(LINES, (
        (Fraction(scenario.monthly_eur) + IPV4_EUR) * EUR_USD * (1 + host_tax),
        scenario.setup_eur * EUR_USD * (1 + host_tax) / MONTHS,
        0, archive_storage, combined_storage - archive_storage, operations_cost,
        scenario.jev, 0, 0, DOMAIN_ANNUAL_USD / MONTHS, scenario.email_usd,
    )))
    return prices, {
        "backup_dump_bytes": backup_dump_bytes, "retained_backup_gb": backup_gb,
        "combined_r2_storage_gb": archive_gb + backup_gb,
        "r2_billed_gb_month": billable_units(archive_gb + backup_gb, 1, 10),
        "r2_class_a": class_a, "r2_class_b": class_b,
        "backup_class_a": backup_class_a, "backup_class_b": backup_class_b,
        "r2_billable_million_class_a": billable_units(class_a, 10**6, 1),
        "r2_billable_million_class_b": billable_units(class_b, 10**6, 10),
        "backup_upload_bytes_per_month": DAYS * backup_dump_bytes,
        "backup_restore_bytes_per_month": backup_dump_bytes,
    }


def cash_month_budget(scenario, prices):
    # Charge a full setup and annual renewal together at month-12 usage.
    other = sum(prices.values()) - prices["host"] - prices["setup"] - prices["domain"] + DOMAIN_ANNUAL_USD
    eur_host = prices["host"] + prices["setup"] * MONTHS
    usd_host = Fraction(scenario.monthly_usd_excluding_ip) + IPV4_USD + scenario.setup_usd
    totals = {
        "hetzner_eur": other + eur_host,
        "hetzner_eur_19_pct_vat": other + eur_host * (1 + HETZNER_VAT),
        "hetzner_usd": other + usd_host,
        "hetzner_usd_19_pct_vat": other + usd_host * (1 + HETZNER_VAT),
    }
    binding = max(totals, key=totals.__getitem__)
    r2_price = prices["archives"] + prices["backup"] + prices["r2_operations"]
    reserve_increment = max(0, scenario.r2_reserve_usd - r2_price)
    allocated_total = totals[binding] + reserve_increment
    return {
        "setup_usd": prices["setup"] * MONTHS, "annual_domain_usd": DOMAIN_ANNUAL_USD,
        "total_usd": totals["hetzner_eur"], "total_usd_exact": str(totals["hetzner_eur"]),
        "headroom_usd": scenario.cap - totals["hetzner_eur"],
        "variants_usd": totals, "variants_usd_exact": {name: str(total) for name, total in totals.items()},
        "binding_variant": binding, "r2_reserve_increment_usd": reserve_increment,
        "binding_total_usd": allocated_total, "binding_total_usd_exact": str(allocated_total),
        "binding_headroom_usd": scenario.cap - allocated_total,
        "pass": allocated_total <= scenario.cap,
    }


def break_even(scenario, cash_total, prices, usage, backup_gb):
    fixed = cash_total - prices["archives"] - prices["backup"]
    fixed_with_reserve = fixed - prices["r2_operations"] + scenario.r2_reserve_usd
    # Included uplink and R2 egress have zero marginal web/SSE charge
    # through the measured load envelope. Additional costs are sensitivities.
    rows = []
    for load, extra in ((Fraction(1, 2), 0), (1, 0), (2, 0), (2, 10), (2, 25), (2, 50)):
        max_archive_gb = 10 + math.floor((scenario.cap - fixed - extra) / R2_STORAGE) - backup_gb
        feasible = max(fixed, fixed_with_reserve) + extra <= scenario.cap and max_archive_gb >= 0
        rows.append({
            "web_sse_load_multiple": load,
            "monthly_page_and_sse_requests": load * (usage["web"]["page_requests"] + usage["web"]["sse_requests"]),
            "monthly_page_and_sse_body_bytes": load * (usage["web"]["page_body_bytes"] + usage["web"]["sse_body_bytes"]),
            "within_tested_web_sse_envelope": load <= 1,
            "additional_monthly_cost_allowance_usd": extra,
            "max_retained_archive_gb": max_archive_gb if feasible else None,
            "additional_archive_gb_vs_modeled": max_archive_gb - usage["stored_archive_gb"] if feasible else None,
            "max_mean_archive_bytes_at_12_months": max_archive_gb * GB / usage["retained_objects"]
            if feasible else None,
        })
    return rows


def capacity(scenario, usage, backup_dump, target, deployment):
    db = usage["postgres"]
    target_db = (target or usage)["postgres"]
    projected_db_bytes = max(db["month_12_bytes"], target_db["month_12_bytes"])
    # Included RAID 1 space, with 50 GB for OS, WAL and temporary working
    # files plus room to stage one compressed dump.
    disk_bytes = projected_db_bytes + 50 * GB + backup_dump
    measured = (target or usage)["host_demand"]
    cpu_cores = max(measured["host_excluding_generator_peak_cpu_cores"],
                    measured["synchronized_axum_next_peak_cpu_cores"])
    memory = max(measured["host_excluding_generator_peak_memory_bytes"],
                 measured["synchronized_axum_next_peak_rss_bytes"])
    # Budget one dump upload within an hour and keep the full observed
    # per-direction traffic, including the fixture's loopback hops.
    network_bps = max(measured["peak_nic_bits_per_second_per_direction"],
                      measured["peak_loopback_bits_per_second_per_direction"]) + backup_dump * 8 / 3600
    ram_limit = scenario.ram_gb * GB
    core_limit = scenario.cores
    disk_limit = scenario.raid_gb * GB
    uplink_limit = GB
    if target is not None:
        ram_limit = min(ram_limit, measured["observed_host_memory_bytes"])
        core_limit = min(core_limit, measured["observed_logical_cpu_count"])
    if deployment is not None:
        disk_limit = min(disk_limit, deployment["raid_1_usable_bytes"])
        uplink_limit = min(uplink_limit, deployment["uplink_bits_per_second"])
    cpu_model = measured["cpu_model"]
    checks = {
        "cpu": cpu_cores <= core_limit,
        "memory": memory <= ram_limit,
        "disk_space": disk_bytes <= disk_limit,
        "network": network_bps <= uplink_limit,
        "db_connections": all(item["axum_pool_limit"] < item["postgres_max_connections"]
                              for item in (db, target_db)),
        "backup_covers_projected_database": backup_dump >= projected_db_bytes / 4,
        "email_plan": (usage["emails_per_month"] <= 3000 and usage["emails_on_busiest_day"] <= 100
                       if scenario.email_usd == 0 else usage["emails_per_month"] <= 50_000),
        "priced_host_proxy_and_mixed_disk_io_measured": (
            target is not None and isinstance(cpu_model, str) and scenario.cpu in cpu_model
            and measured["separate_public_edge"] is True and "public_edge_proxy" in measured["process_trees"]
        ),
        "priced_deployment_matches": (
            deployment is not None and deployment["sku"] == scenario.sku and deployment["region"] == "FSN1"
        ),
    }
    return {
        "sku": scenario.sku, "region": "FSN1", "cpu_demand_cores": cpu_cores,
        "physical_cores": scenario.cores, "cpu_limit_cores": core_limit,
        "memory_demand_bytes": memory, "memory_limit_bytes": ram_limit,
        "month_12_database_bytes": projected_db_bytes,
        "disk_demand_bytes": disk_bytes, "raid_1_disk_limit_bytes": disk_limit,
        "network_demand_bits_per_sec": network_bps, "network_limit_bits_per_sec": uplink_limit,
        "target_host_demand": measured if target is not None else None,
        "target_host_postgres": target_db if target is not None else None,
        "checks": checks, "pass": all(checks.values()),
    }


def evaluate(scenario, usage, baseline_db, target=None, deployment=None):
    dump = Fraction(baseline_db) * scenario.backup_multiple / 4
    prices, r2 = costs(scenario, usage, dump)
    sizing = capacity(scenario, usage, dump, target, deployment)
    old = {name: Fraction(value) for name, value in zip(LINES, scenario.old_usd)}
    total = sum(prices.values())
    baseline = sum(old.values())
    upfront_setup_total = total + prices["setup"] * (MONTHS - 1)
    cash = cash_month_budget(scenario, prices)
    traffic_bytes = (
        usage["web"]["page_body_bytes"] + usage["web"]["sse_body_bytes"]
        + usage["non_web_body_bytes"] + r2["backup_upload_bytes_per_month"] + r2["backup_restore_bytes_per_month"]
    )
    host_requests = (
        usage["web"]["page_requests"] + usage["web"]["sse_requests"] + usage["heartbeats"]
        + usage["submission_api_requests"] + usage["submissions"] * usage["archive"]["get_per_archive"]
        + r2["r2_class_a"] + r2["r2_class_b"] - usage["archive_class_a"] - usage["archive_class_b"]
    )
    return {
        "step_4_total_usd": baseline, "step_4_headroom_usd": scenario.cap - baseline,
        "scenario": {"monthly_active_users": MAU, "monthly_logged_hours": LOGGED_HOURS,
                     "submission_participation_pct": scenario.participation_pct,
                     "retention_months": MONTHS, "daily_active_web_seconds": ACTIVE_SECONDS // DAYS,
                     "backup_multiple_of_base": scenario.backup_multiple},
        "monthly_usd": total, "monthly_usd_exact": str(total),
        "monthly_delta_usd": total - baseline, "headroom_usd": scenario.cap - total,
        "headroom_with_upfront_setup_usd": scenario.cap - upfront_setup_total,
        "ceiling_usd": scenario.cap, "amortized_price_pass": total <= scenario.cap,
        "cash_month": cash, "price_pass": cash["pass"],
        "pass": cash["pass"] and sizing["pass"],
        "lines": {line: {"old_usd": old[line], "new_usd": prices[line], "delta_usd": prices[line] - old[line]}
                  for line in LINES},
        "total_host_body_bytes_per_month": traffic_bytes,
        "total_host_http_requests_per_month": host_requests,
        "estimated_host_wire_bytes_per_month": (traffic_bytes + 1024 * host_requests) * Fraction("1.05"),
        "usage": usage, "r2": r2, "capacity": sizing,
        "sensitivity_monthly_usd": {
            "historical_r2_price": sum(costs(scenario, usage, dump, rate=R2_HISTORICAL)[0].values()),
            "double_archive_bytes_or_retention": sum(costs(scenario, usage, dump, archive_scale=2)[0].values()),
            "hetzner_19_pct_vat": sum(costs(scenario, usage, dump, host_tax=HETZNER_VAT)[0].values()),
            "hetzner_usd_billing": total - prices["host"] - prices["setup"]
            + Fraction(scenario.monthly_usd_excluding_ip) + IPV4_USD + Fraction(scenario.setup_usd, MONTHS),
            "steady_state_after_setup": total - prices["setup"],
            "month_12_usage_with_upfront_setup": upfront_setup_total,
        },
        "frame_web_sse_break_even": break_even(
            scenario, cash["variants_usd"][cash["binding_variant"]], prices, usage, r2["retained_backup_gb"],
        ),
    }


def as_decimal(value):
    if not isinstance(value, Fraction):
        raise TypeError(f"cannot encode {type(value)}")
    with localcontext() as context:
        context.prec = 24
        return str(Decimal(value.numerator) / value.denominator)


def load_usage(path, scenario, revision, run_id=None, *, projection_only=False):
    report, digest = read_report(path)
    try:
        mixed = validate(report, scenario, revision, run_id, projection_only=projection_only)
        stage = {"pass": report["pass"], "ingest_p95_ms": Fraction(report["ingest_ms"]["p95"]),
                 "ingest_p95_limit_ms": INGEST_P95_LIMIT_MS}
        return monthly_usage(report, mixed, scenario), digest, stage
    except EvidenceError as error:
        raise EvidenceError(f"{path}: {error}") from error


def load_deployment(path, report_digest):
    details, digest = read_report(path)
    try:
        require(report_digest is not None and at(details, "report_sha256") == report_digest,
                "deployment details must identify the corresponding priced-host report by SHA-256")
        for field in ("sku", "region"):
            value = at(details, field)
            require(isinstance(value, str) and value.strip(), f"invalid {field}")
        for field in ("raid_1_usable_bytes", "uplink_bits_per_second"):
            quantity(details, field)
        return details, digest
    except EvidenceError as error:
        raise EvidenceError(f"{path}: {error}") from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True, help="full Git SHA from the Ticket 27 build")
    parser.add_argument("--run-url", required=True, help="canonical GitHub Actions run URL")
    parser.add_argument("--base", required=True, type=Path, help="Ticket 27 7650 ms report")
    parser.add_argument("--peak", required=True, type=Path, help="Ticket 27 2000 ms report")
    parser.add_argument("--base-host-report", type=Path, help="same stage repeated on the priced base tier")
    parser.add_argument("--peak-host-report", type=Path, help="same stage repeated on the priced peak tier")
    parser.add_argument("--base-deployment", type=Path, help="deployment details for the priced base report")
    parser.add_argument("--peak-deployment", type=Path, help="deployment details for the priced peak report")
    parser.add_argument("--projection-only", action="store_true",
                        help="price CI reports even if ingest latency alone failed, and always exit nonzero")
    args = parser.parse_args()
    try:
        require(re.fullmatch(r"[0-9a-f]{40}", args.revision), "expected full Git revision")
        run = re.fullmatch(r"https://github\.com/rubixnet/bounty/actions/runs/([0-9]+)", args.run_url)
        require(run, "expected a canonical Traction GitHub Actions run URL")
        require(not args.projection_only or not any((args.base_host_report, args.peak_host_report,
                                                    args.base_deployment, args.peak_deployment)),
                "projection-only mode cannot use priced-host reports or deployment details")
        result = {"revision": args.revision, "run": args.run_url, "pricing_checked": "2026-12-16",
                  "projection_only": args.projection_only}
        for key, scenario, path, host_path, deployment_path in (
            ("base", BASE, args.base, args.base_host_report, args.base_deployment),
            ("peak", PEAK, args.peak, args.peak_host_report, args.peak_deployment),
        ):
            usage, digest, stage = load_usage(path, scenario, args.revision, run.group(1),
                                              projection_only=args.projection_only)
            target = target_digest = None
            deployment = deployment_digest = None
            if host_path is not None:
                target, target_digest, _ = load_usage(host_path, scenario, args.revision)
                require(target_digest != digest, f"{host_path}: priced-host report must come from a separate measurement")
            if deployment_path is not None:
                deployment, deployment_digest = load_deployment(deployment_path, target_digest)
            if key == "base":
                baseline_db = max(item["postgres"]["month_12_bytes"] for item in (usage, target or usage))
            result[key] = evaluate(scenario, usage, baseline_db, target, deployment)
            result[key]["stage"] = stage
            result[key]["report_sha256"] = digest
            result[key]["priced_host_report_sha256"] = target_digest
            result[key]["deployment_details_sha256"] = deployment_digest
        former_prices, _ = costs(FORMER_PEAK, result["peak"]["usage"], result["peak"]["r2"]["backup_dump_bytes"])
        former_total = sum(former_prices.values())
        result["former_peak_ax102_1"] = {
            "ceiling_usd": FORMER_PEAK.cap,
            "monthly_usd": former_total, "monthly_usd_exact": str(former_total),
            "amortized_price_pass": former_total <= FORMER_PEAK.cap,
            "cash_month": cash_month_budget(FORMER_PEAK, former_prices),
        }
    except EvidenceError as error:
        print(error, file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2, default=as_decimal))
    return 0 if result["base"]["pass"] and result["peak"]["pass"] else 1


if __name__ == "__main__":
    sys.exit(main())
