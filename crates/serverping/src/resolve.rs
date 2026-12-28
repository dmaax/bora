//! Port of `ui/pages/instance/McResolver.cpp`: the `_minecraft._tcp` SRV
//! record of the domain (always, even with a port), then its first address.

use std::net::{IpAddr, SocketAddr};

use crate::DEFAULT_TIMEOUT;

/// A `QDnsServiceRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvRecord {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    /// Without the final dot, like Qt gives it.
    pub target: String,
}

/// `qt_qdnsservicerecord_sort` (Qt 6 `qdnslookup.cpp`), the order of
/// `QDnsLookup::serviceRecords()`: by priority, and within one priority
/// randomly by weight (RFC 2782). `bounded(n)` is a random number in `0..n`.
pub fn sort_srv(records: &mut [SrvRecord], mut bounded: impl FnMut(u32) -> u32) {
    if records.len() <= 1 {
        return;
    }
    // By priority; with equal priorities, zero weight first.
    records.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| (b.weight == 0).cmp(&(a.weight == 0))));
    let mut i = 0;
    while i < records.len() {
        let priority = records[i].priority;
        let mut slice: Vec<SrvRecord> = records[i..].iter().take_while(|r| r.priority == priority).cloned().collect();
        let mut slice_weight: u32 = slice.iter().map(|r| u32::from(r.weight)).sum();
        while !slice.is_empty() {
            let threshold = bounded(slice_weight + 1);
            let mut summed = 0;
            // Qt always finds one: the last record reaches the full weight.
            let j = slice
                .iter()
                .position(|r| {
                    summed += u32::from(r.weight);
                    summed >= threshold
                })
                .unwrap_or(slice.len() - 1);
            slice_weight -= u32::from(slice[j].weight);
            records[i] = slice.remove(j);
            i += 1;
        }
    }
}

/// A random number in `0..n`, for [`sort_srv`].
fn bounded(n: u32) -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(n);
    (hasher.finish() % u64::from(n.max(1))) as u32
}

/// `QDnsLookup` of type SRV, sorted like Qt.
async fn lookup_srv(domain: &str) -> Result<Vec<SrvRecord>, String> {
    let resolver = hickory_resolver::Resolver::builder_tokio().map_err(|e| e.to_string())?.build();
    let lookup = resolver.srv_lookup(format!("_minecraft._tcp.{domain}")).await.map_err(|e| e.to_string())?;
    let mut records: Vec<SrvRecord> = lookup
        .iter()
        .map(|r| SrvRecord {
            priority: r.priority(),
            weight: r.weight(),
            port: r.port(),
            target: r.target().to_utf8().trim_end_matches('.').to_owned(),
        })
        .collect();
    sort_srv(&mut records, bounded);
    Ok(records)
}

/// The rest of `pingWithDomainSRV` once the SRV lookup is done, and
/// `pingWithDomainA`: a failed or empty SRV lookup keeps `domain:port`.
pub async fn resolve_after_srv(domain: &str, port: u16, srv: Result<Vec<SrvRecord>, String>) -> Result<SocketAddr, String> {
    let (domain, port) = match srv.as_deref() {
        Ok([first, ..]) => (first.target.as_str(), first.port),
        // "SRV record lookup failed" / "no SRV entries found": try the A record.
        _ => (domain, port),
    };
    // `QHostInfo::lookupHost`, the system resolver; its first address.
    let mut addresses = match tokio::time::timeout(DEFAULT_TIMEOUT, tokio::net::lookup_host((domain, port))).await {
        Ok(Ok(addresses)) => addresses,
        _ => return Err("A record lookup failed".into()),
    };
    addresses.next().ok_or_else(|| "No A entries found for domain".into())
}

/// `McResolver::ping`: where to connect for `domain:port`.
pub async fn resolve(domain: &str, port: u16) -> Result<SocketAddr, String> {
    // An address has no SRV record; Prism asks anyway (D-031).
    if let Ok(ip) = domain.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    let srv = tokio::time::timeout(DEFAULT_TIMEOUT, lookup_srv(domain)).await.unwrap_or_else(|_| Err("timed out".into()));
    resolve_after_srv(domain, port, srv).await
}
