//! Live smoke test against meta.prismlauncher.org (network required):
//! `cargo test -p bora-net --test live_meta -- --ignored`

use std::time::Duration;

use bora_net::checksum::Algorithm;
use bora_net::job::{build_client, Proxy};
use bora_net::{Download, DownloadOutcome, JobConfig, NetJob, Sink};
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "needs network"]
async fn meta_index_and_package_sha256() {
    let cfg = JobConfig { concurrency: 2, retry_limit: 1, transfer_timeout: Duration::from_secs(15), user_agent: "bora-smoke-test/0".into() };
    let job = NetJob::new(build_client(&Proxy::System).unwrap(), cfg, None);
    let base = "https://meta.prismlauncher.org/v1";
    let r = job.run(vec![Download::new(format!("{base}/index.json"), Sink::Memory)], None, CancellationToken::new()).await;
    let DownloadOutcome::Memory(index) = r.into_iter().next().unwrap().unwrap() else { panic!() };
    let v: serde_json::Value = serde_json::from_slice(&index).unwrap();
    let sha = v["packages"].as_array().unwrap().iter().find(|p| p["uid"] == "net.minecraft").unwrap()["sha256"].as_str().unwrap().to_owned();
    // The index's sha256 is the checksum of <uid>/index.json; the engine verifies it.
    let d = Download::new(format!("{base}/net.minecraft/index.json"), Sink::Memory).checksum(Algorithm::Sha256, &sha);
    let r = job.run(vec![d], None, CancellationToken::new()).await;
    assert!(matches!(r[0], Ok(DownloadOutcome::Memory(ref b)) if b.len() > 10_000), "{:?}", r[0].as_ref().err());
}
