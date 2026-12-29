//! Live check (network): download vanilla 1.21.4's libraries and asset index from
//! the real servers with our engine and compare them byte-for-byte with the files
//! Prism 12.0.0 downloaded into the oracle cache.
//! `BORA_ORACLE_CACHE=<repo>/oracle/cache cargo test -p bora-gamefiles --test live_vs_oracle -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bora_gamefiles::plan::{plan_asset_index, plan_libraries};
use bora_gamefiles::run::Updater;
use bora_meta::{instance_profile, RuntimeContext};
use bora_net::job::{build_client, Proxy};
use bora_net::{JobConfig, MetaCache, NetJob};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs network and the oracle cache"]
async fn vanilla_1_21_4_matches_prism_downloads() {
    let oracle = PathBuf::from(std::env::var("BORA_ORACLE_CACHE").expect("BORA_ORACLE_CACHE"));
    let scenario = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/prism-12/vanilla-1.21.4");
    let ctx = RuntimeContext { java_architecture: "64".into(), java_real_architecture: "amd64".into(), system: "linux".into() };
    let inst = scenario.join("after/instances/inst");
    let built = instance_profile::build(&inst, &scenario.join("meta"), &ctx).unwrap();
    let plan = plan_libraries(&built.profile, &ctx, &inst);

    let data = tempfile::tempdir().unwrap();
    let cache = Arc::new(Mutex::new(MetaCache::with_prism_bases(data.path())));
    let cfg = JobConfig { concurrency: 6, retry_limit: 2, transfer_timeout: Duration::from_secs(15), user_agent: "bora-e2e/0".into() };
    let job = Arc::new(NetJob::new(build_client(&Proxy::System).unwrap(), cfg, Some(cache.clone())));
    let up = Updater { job, cache, cancel: CancellationToken::new() };
    up.libraries(&plan).await.unwrap();
    let mut compared = 0;
    for d in &plan.downloads {
        let ours = std::fs::read(data.path().join("libraries").join(&d.storage)).unwrap();
        let prism = std::fs::read(oracle.join("libraries").join(&d.storage)).unwrap();
        assert!(ours == prism, "{} differs", d.storage);
        compared += 1;
    }
    let idx = plan_asset_index(&built.profile, data.path()).unwrap();
    // Only the index: objects for a modern version are ~400 MB.
    let job = NetJob::new(build_client(&Proxy::System).unwrap(), JobConfig::default(), None);
    let d = bora_net::Download::new(&idx.url, bora_net::Sink::File(idx.path.clone())).checksum(bora_net::checksum::Algorithm::Sha1, &idx.sha1);
    job.run(vec![d], None, CancellationToken::new()).await[0].as_ref().unwrap();
    assert_eq!(std::fs::read(&idx.path).unwrap(), std::fs::read(oracle.join("assets/indexes").join(format!("{}.json", idx.id))).unwrap());
    eprintln!("compared {compared} libraries + asset index {}", idx.id);
    assert!(compared > 60);
}
