//! Settings → Labs → auto_device: which device a new chat starts on when its
//! project is checked out on several. Scored from each device's `DeviceStats`
//! report like T3 Code's load balancing: free CPU times free memory.

use serde_json::Value;

/// A device's free capacity from its `DeviceStats` report: logical cores ×
/// idle CPU share × free memory share. `None` when the report lacks what it
/// takes, or the device is nearly out of CPU (95% busy) or memory (5% free).
/// An engine too old to report `cpu.usage` is judged by its 1-minute load.
pub fn capacity(stats: &Value) -> Option<f64> {
    let cores = stats["cpu"]["logicalCores"].as_f64().filter(|c| *c > 0.0)?;
    let busy = stats["cpu"]["usage"]
        .as_f64()
        .or_else(|| stats["loadAverage"]["one"].as_f64().map(|load| load / cores))?
        .clamp(0.0, 1.0);
    let total = stats["memory"]["totalBytes"].as_f64().filter(|t| *t > 0.0)?;
    let free = stats["memory"]["availableBytes"].as_f64()? / total;
    if busy >= 0.95 || free <= 0.05 {
        return None;
    }
    Some(cores * (1.0 - busy) * free)
}

/// The device among `candidates` (id, report, weight 0–100) with the most
/// [`capacity`] × weight; on a tie the earlier one (callers list this device
/// first). Weight 0 is never picked. `None` when none qualifies.
pub fn least_loaded<'a>(
    candidates: impl IntoIterator<Item = (&'a str, &'a Value, u8)>,
) -> Option<&'a str> {
    let mut best: Option<(&str, f64)> = None;
    for (id, stats, weight) in candidates {
        if weight == 0 {
            continue;
        }
        if let Some(free) = capacity(stats).map(|free| free * f64::from(weight))
            && best.is_none_or(|(_, most)| free > most)
        {
            best = Some((id, free));
        }
    }
    best.map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(cores: u32, usage: f64, free_gb: u64) -> Value {
        json!({
            "cpu": { "logicalCores": cores, "usage": usage },
            "memory": { "totalBytes": 16u64 << 30, "availableBytes": free_gb << 30 },
        })
    }

    #[test]
    fn the_device_with_the_most_free_cpu_and_memory_wins() {
        let laptop = report(8, 0.70, 4);
        let server = report(16, 0.20, 12);
        assert_eq!(least_loaded([("laptop", &laptop, 50), ("server", &server, 50)]), Some("server"));
        // A tie keeps the first (this device).
        assert_eq!(least_loaded([("a", &laptop, 50), ("b", &laptop, 50)]), Some("a"));
        // Weights scale the score (idle 8 × 1 × 1 × 100 = 800 beats server
        // 16 × 0.8 × 0.75 × 25 = 240); Manual only is never picked.
        let idle = report(8, 0.0, 16);
        assert_eq!(least_loaded([("laptop", &idle, 100), ("server", &server, 25)]), Some("laptop"));
        assert_eq!(least_loaded([("laptop", &laptop, 50), ("server", &server, 0)]), Some("laptop"));
        // Nearly out of CPU or memory, or no report: never picked.
        let pegged = report(64, 0.96, 12);
        let full = report(64, 0.0, 0);
        let empty = json!({});
        assert_eq!(least_loaded([("p", &pegged, 50), ("f", &full, 50), ("e", &empty, 50)]), None);
        assert_eq!(least_loaded([("p", &pegged, 50), ("laptop", &laptop, 50)]), Some("laptop"));
        // An older engine: its load average stands in for usage.
        let old = json!({
            "cpu": { "logicalCores": 8 }, "loadAverage": { "one": 2.0 },
            "memory": { "totalBytes": 100, "availableBytes": 50 },
        });
        assert_eq!(capacity(&old), Some(8.0 * 0.75 * 0.5));
    }
}
