//! Common-clock process tree and host samples. Linux CI uses raw procfs
//! counters. Other platforms can run a smoke check with ps RSS.
use super::*;

const PERIOD_MS: u64 = 200;
type Roots = BTreeMap<&'static str, u32>;

#[derive(Clone, Default, Serialize)]
struct Usage {
    processes: usize,
    rss_bytes: u64,
    cpu_ticks: Option<u64>,
}

#[derive(Serialize)]
struct Sample {
    elapsed_us: u64,
    unix_ms: u64,
    trees: BTreeMap<&'static str, Usage>,
    host: Option<Host>,
}

#[derive(Serialize)]
struct Host {
    memory_total_bytes: u64,
    memory_available_bytes: u64,
    cpu_ticks_active: u64,
    cpu_ticks_total: u64,
    interfaces: BTreeMap<String, [u64; 2]>,
    block_devices: BTreeMap<String, [u64; 2]>,
}

struct Proc {
    parent: u32,
    started: u64,
    rss_bytes: u64,
    cpu: u64,
}

fn command(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(super) fn versions() -> Value {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.split_once(':')
                    .filter(|(k, _)| k.trim() == "model name")
                    .map(|(_, v)| v.trim().to_owned())
            })
        });
    json!({ "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
        "kernel": command("uname", &["-sr"]), "cpu_model": cpu.or_else(|| command("sysctl", &["-n","machdep.cpu.brand_string"])),
        "logical_cpu_count": std::thread::available_parallelism().ok().map(|n| n.get()),
        "node": command("node", &["--version"]), "runner": std::env::var("ImageOS").ok(),
        "runner_image": std::env::var("ImageVersion").ok(), "run_id": std::env::var("GITHUB_RUN_ID").ok(),
        "web_build": "Next.js standalone", "s3_image": std::env::var("TRACTION_LOAD_S3_IMAGE").ok(),
        "postgres_image": std::env::var("TRACTION_LOAD_POSTGRES_IMAGE").ok() })
}

fn proc_tree(page_size: u64) -> Option<BTreeMap<u32, Proc>> {
    let mut data = BTreeMap::new();
    for path in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(pid) = path.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(path.path().join("stat")) else {
            continue;
        };
        let Some((_, fields)) = stat.rsplit_once(") ") else {
            continue;
        };
        let fields: Vec<_> = fields.split_whitespace().take(22).collect();
        let field = |i: usize| {
            fields
                .get(i)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        };
        data.insert(
            pid,
            Proc {
                parent: field(1) as u32,
                started: field(19),
                rss_bytes: field(21) * page_size,
                cpu: field(11) + field(12),
            },
        );
    }
    Some(data)
}

fn host() -> Option<Host> {
    let mem = std::fs::read_to_string("/proc/meminfo").ok()?;
    let cpu = std::fs::read_to_string("/proc/stat").ok()?;
    let totals: Vec<u64> = cpu
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let mem_bytes = |label: &str| {
        mem.lines().find_map(|line| {
            line.strip_prefix(label)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
                .map(|n| n * 1024)
        })
    };
    let interfaces = std::fs::read_to_string("/proc/net/dev")
        .ok()?
        .lines()
        .skip(2)
        .filter_map(|line| {
            let (name, fields) = line.split_once(':')?;
            let fields: Vec<_> = fields.split_whitespace().collect();
            Some((
                name.trim().to_owned(),
                [fields.first()?.parse().ok()?, fields.get(8)?.parse().ok()?],
            ))
        })
        .collect();
    let block_devices = std::fs::read_to_string("/proc/diskstats")
        .ok()?
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            let name = *fields.get(2)?;
            if name.starts_with("loop") || name.starts_with("ram") {
                return None;
            }
            Some((
                name.to_owned(),
                [fields.get(5)?.parse().ok()?, fields.get(9)?.parse().ok()?],
            ))
        })
        .collect();
    let total = totals.iter().sum::<u64>();
    Some(Host {
        memory_total_bytes: mem_bytes("MemTotal:")?,
        memory_available_bytes: mem_bytes("MemAvailable:")?,
        cpu_ticks_active: total - totals.get(3)? - totals.get(4)?,
        cpu_ticks_total: total,
        interfaces,
        block_devices,
    })
}

fn tree_of(pid: u32, roots: &Roots, procs: &BTreeMap<u32, Proc>) -> Option<&'static str> {
    let mut ancestor = pid;
    loop {
        if let Some((&name, _)) = roots.iter().find(|(_, root)| **root == ancestor) {
            return Some(name);
        }
        let parent = procs.get(&ancestor)?.parent;
        if parent < 2 || parent == ancestor {
            return None;
        }
        ancestor = parent;
    }
}

fn ps_tree() -> BTreeMap<u32, Proc> {
    command("ps", &["-ax", "-o", "pid=,ppid=,rss="])
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let parent = fields.next()?.parse().ok()?;
            let rss_bytes = fields.next()?.parse::<u64>().ok()? * 1024;
            Some((
                pid,
                Proc {
                    parent,
                    rss_bytes,
                    started: 0,
                    cpu: 0,
                },
            ))
        })
        .collect()
}

pub(crate) struct Sampler {
    stop: watch::Sender<bool>,
    task: JoinHandle<Vec<Sample>>,
    ticks_per_sec: Option<u64>,
    roots: Roots,
}

impl Sampler {
    pub fn start(roots: Roots) -> Self {
        let (stop, mut running) = watch::channel(false);
        let ticks_per_sec = cfg!(target_os = "linux")
            .then(|| command("getconf", &["CLK_TCK"]))
            .flatten()
            .and_then(|v| v.parse().ok());
        let page_size = command("getconf", &["PAGESIZE"])
            .and_then(|v| v.parse().ok())
            .unwrap_or(4096);
        let sample_roots = roots.clone();
        let task = tokio::spawn(async move {
            let start = Instant::now();
            let mut prior = BTreeMap::new();
            let mut samples = Vec::new();
            let mut tick = tokio::time::interval(Duration::from_millis(PERIOD_MS));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! { _ = running.changed() => {}, _ = tick.tick() => {} }
                let elapsed_us = start.elapsed().as_micros() as u64;
                let unix_ms = now_ms();
                let host = host();
                let procs = proc_tree(page_size).unwrap_or_else(ps_tree);
                let mut trees: BTreeMap<_, _> = sample_roots
                    .keys()
                    .map(|&name| {
                        (
                            name,
                            Usage {
                                cpu_ticks: ticks_per_sec.map(|_| 0),
                                ..Usage::default()
                            },
                        )
                    })
                    .collect();
                for (&pid, proc) in &procs {
                    if let Some(name) = tree_of(pid, &sample_roots, &procs) {
                        let usage = trees.get_mut(name).expect("known root");
                        usage.processes += 1;
                        usage.rss_bytes += proc.rss_bytes;
                        if let Some(cpu) = &mut usage.cpu_ticks {
                            let then = prior.get(&(pid, proc.started)).copied();
                            *cpu += match then {
                                Some(then) => proc.cpu.saturating_sub(then),
                                None if !samples.is_empty() => proc.cpu,
                                None => 0,
                            };
                        }
                    }
                }
                prior = procs
                    .into_iter()
                    .map(|(pid, p)| ((pid, p.started), p.cpu))
                    .collect();
                samples.push(Sample {
                    elapsed_us,
                    unix_ms,
                    trees,
                    host,
                });
                if *running.borrow() {
                    return samples;
                }
            }
        });
        Self {
            stop,
            task,
            ticks_per_sec,
            roots,
        }
    }

    pub async fn finish(self) -> Result<ResourceReport, String> {
        let _ = self.stop.send(true);
        let samples = self.task.await.map_err(|e| e.to_string())?;
        let axum_rss = samples
            .iter()
            .filter_map(|s| s.trees.get("axum"))
            .filter(|u| u.rss_bytes > 0)
            .map(|u| u.rss_bytes as f64 / 1_048_576.0);
        let idle_axum_mib = axum_rss.clone().next();
        let peak_axum_mib = axum_rss.reduce(f64::max);
        let usage = |s: &Sample, key: &str| s.trees.get(key).cloned().unwrap_or_default();
        let full_host = samples.len() >= 3
            && self.ticks_per_sec.is_some()
            && samples.iter().all(|s| {
                s.host.is_some()
                    && ["axum", "next", "postgres", "object_store", "generator"]
                        .iter()
                        .all(|name| usage(s, name).rss_bytes > 0)
            });
        let elapsed_sec = samples
            .last()
            .map_or(0.0, |s| s.elapsed_us as f64 / 1_000_000.0);
        let cpu_sec = |ticks: u64| self.ticks_per_sec.map(|hz| ticks as f64 / hz as f64);
        let avg_cores = |ticks: u64| {
            cpu_sec(ticks)
                .filter(|_| elapsed_sec > 0.0)
                .map(|sec| sec / elapsed_sec)
        };
        let peak_cores = |names: &[&str]| {
            let hz = self.ticks_per_sec?;
            samples
                .windows(2)
                .filter_map(|pair| {
                    let elapsed = pair[1].elapsed_us.checked_sub(pair[0].elapsed_us)?;
                    let ticks = names
                        .iter()
                        .filter_map(|name| usage(&pair[1], name).cpu_ticks)
                        .sum::<u64>();
                    (elapsed > 0).then(|| ticks as f64 * 1_000_000.0 / (elapsed as f64 * hz as f64))
                })
                .reduce(f64::max)
        };
        let mut summary = BTreeMap::new();
        for &name in self.roots.keys() {
            let rss = samples.iter().map(|s| usage(s, name).rss_bytes).max();
            let cpu: u64 = samples
                .iter()
                .filter_map(|s| usage(s, name).cpu_ticks)
                .sum();
            summary.insert(
                name,
                json!({ "peak_rss_bytes": rss, "cpu_ticks": self.ticks_per_sec.map(|_| cpu),
                    "cpu_sec": cpu_sec(cpu), "average_cpu_cores": avg_cores(cpu), "peak_sampled_cpu_cores": peak_cores(&[name]),
                    "max_open_files": std::fs::read_to_string(format!("/proc/{}/limits", self.roots[name]))
                        .ok().and_then(|lines| lines.lines().find_map(|line| line.strip_prefix("Max open files")
                            .map(|line| line.split_whitespace().take(2).collect::<Vec<_>>().join(" ")))) }),
            );
        }
        let peak_combined = samples
            .iter()
            .map(|s| usage(s, "axum").rss_bytes + usage(s, "next").rss_bytes)
            .max();
        let combined_cpu: u64 = samples
            .iter()
            .flat_map(|s| [usage(s, "axum").cpu_ticks, usage(s, "next").cpu_ticks])
            .flatten()
            .sum();
        let generator_ticks: u64 = samples
            .iter()
            .filter_map(|s| usage(s, "generator").cpu_ticks)
            .sum();
        let host_cpu = samples
            .first()
            .and_then(|s| s.host.as_ref())
            .zip(samples.last().and_then(|s| s.host.as_ref()))
            .map(|(first, last)| {
                last.cpu_ticks_active
                    .saturating_sub(first.cpu_ticks_active)
                    .saturating_sub(generator_ticks)
            });
        let host_mem = samples
            .iter()
            .filter_map(|s| {
                s.host.as_ref().map(|h| {
                    h.memory_total_bytes
                        .saturating_sub(h.memory_available_bytes)
                        .saturating_sub(usage(s, "generator").rss_bytes)
                })
            })
            .max();
        Ok(ResourceReport {
            full_host,
            idle_axum_mib,
            peak_axum_mib,
            data: json!({
                "full_host_counters": full_host, "sample_period_ms": PERIOD_MS,
                "elapsed_sec": elapsed_sec, "cpu_ticks_per_second": self.ticks_per_sec,
                "series": samples, "process_trees": summary,
                "combined_axum_next": { "peak_concurrent_rss_bytes": peak_combined,
                    "cpu_ticks": self.ticks_per_sec.map(|_| combined_cpu), "cpu_sec": cpu_sec(combined_cpu),
                    "average_cpu_cores": avg_cores(combined_cpu), "peak_sampled_cpu_cores": peak_cores(&["axum", "next"]) },
                "host_excluding_generator_estimate": { "cpu_active_ticks": host_cpu,
                    "cpu_sec": host_cpu.and_then(cpu_sec), "average_cpu_cores": host_cpu.and_then(avg_cores),
                    "peak_used_memory_bytes": host_mem },
                "interface_value_order": ["rx_bytes", "tx_bytes"],
                "block_value_order": ["sectors_read", "sectors_written"], "block_sector_bytes": 512
            }),
        })
    }
}

pub(crate) struct ResourceReport {
    pub full_host: bool,
    pub idle_axum_mib: Option<f64>,
    pub peak_axum_mib: Option<f64>,
    pub data: Value,
}

pub(super) async fn postgres(pool: &PgPool) -> Result<Value, String> {
    let settings: BTreeMap<String, (String, Option<String>)> =
        sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT name, setting, unit FROM pg_settings WHERE name IN (
          'server_version','max_connections','shared_buffers','effective_cache_size','work_mem',
          'maintenance_work_mem','fsync','synchronous_commit','full_page_writes','max_wal_size',
          'max_worker_processes','max_parallel_workers','autovacuum') ORDER BY name",
        )
        .fetch_all(pool)
        .await
        .map_err(sql)?
        .into_iter()
        .map(|(key, value, unit)| (key, (value, unit)))
        .collect();
    let relations = sqlx::query_as::<_, (String, i64, i64, i64)>(
        "WITH RECURSIVE rels AS (
            SELECT c.relname::text AS name,c.oid FROM pg_class c JOIN pg_namespace n ON c.relnamespace=n.oid
            WHERE n.nspname='public' AND c.relkind IN ('r','p') AND NOT c.relispartition
            UNION ALL
            SELECT rels.name,i.inhrelid FROM rels JOIN pg_inherits i ON i.inhparent=rels.oid
        )
        SELECT name, sum(pg_table_size(oid))::bigint, sum(pg_indexes_size(oid))::bigint,
               sum(pg_total_relation_size(oid))::bigint FROM rels GROUP BY name ORDER BY name")
        .fetch_all(pool).await.map_err(sql)?;
    let relations: BTreeMap<_, _> = relations
        .into_iter()
        .map(|(name, table, indexes, total)| {
            (
                name,
                json!({"table_including_toast": table, "indexes": indexes, "total": total}),
            )
        })
        .collect();
    let database_bytes: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(pool)
        .await
        .map_err(sql)?;
    Ok(
        json!({ "database_bytes": database_bytes, "relation_bytes": relations, "settings_value_and_unit": settings }),
    )
}

pub(crate) fn sample_ingest(pid: u32) -> Sampler {
    Sampler::start(BTreeMap::from([("axum", pid)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_root_prevents_counting_services_as_generator_children() {
        let roots = BTreeMap::from([("generator", 2), ("axum", 3)]);
        let proc = |parent| Proc {
            parent,
            started: 0,
            rss_bytes: 0,
            cpu: 0,
        };
        let processes = BTreeMap::from([(2, proc(1)), (3, proc(2)), (4, proc(3)), (5, proc(2))]);
        assert_eq!(tree_of(4, &roots, &processes), Some("axum"));
        assert_eq!(tree_of(5, &roots, &processes), Some("generator"));
    }
}
