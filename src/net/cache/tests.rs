use super::Cache;
use crate::net::{HttpRequest, Net, NetError, origin::Origin};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const PUBLIC: &str = "Cache-Control: public, max-age=2678400\r\nETag: \"v1\"\r\n";
const SWF: &str = "Content-Type: application/x-shockwave-flash\r\n";

fn ok(headers: &str, body: &str) -> String {
    format!(
        "200 OK\r\n{SWF}{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn stored_file(dir: &tempfile::TempDir) -> PathBuf {
    let mut files = fs::read_dir(dir.path()).unwrap();
    files.next().unwrap().unwrap().path()
}

fn age(path: &Path) -> Duration {
    let modified = path.metadata().unwrap().modified().unwrap();
    modified.elapsed().unwrap()
}

async fn fetch(net: &Net, request: HttpRequest) -> Result<Vec<u8>, NetError> {
    let url = request.url.clone();
    let head = net.fetch(request).await?;
    assert_eq!(head.url, url);
    assert_eq!(head.status, 200);
    assert_eq!(
        head.content_type.as_deref(),
        Some("application/x-shockwave-flash")
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = head.body.next_chunk().await? {
        bytes.extend(chunk);
    }
    assert_eq!(head.length, Some(bytes.len() as u64));
    Ok(bytes)
}

#[tokio::test]
async fn tabs_share_downloads_and_revalidate_changed_versions_without_sharing_cookies() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().into(), 4096);
    let mut origin = Origin::new([
        ok(&format!("{PUBLIC}Set-Cookie: tab=one; Path=/\r\n"), "first"),
        ok("", "a"),
        ok("", "b"),
        format!("304 Not Modified\r\n{PUBLIC}\r\n"),
        ok(&PUBLIC.replace("v1", "v3"), "updated"),
    ])
    .await;
    let a = origin.client(cache.clone());
    let b = origin.client(cache);
    let (one, two) = tokio::join!(
        fetch(&a, origin.request("map.swf?v=1")),
        fetch(&b, origin.request("map.swf?v=1")),
    );
    assert_eq!(one.unwrap(), b"first");
    assert_eq!(two.unwrap(), b"first");
    assert!(
        !origin
            .requests
            .try_recv()
            .unwrap()
            .contains("if-none-match")
    );
    assert!(origin.requests.try_recv().is_err());
    fetch(&a, origin.request("a.swf")).await.unwrap();
    fetch(&b, origin.request("b.swf")).await.unwrap();
    let requests = [
        origin.requests.try_recv().unwrap(),
        origin.requests.try_recv().unwrap(),
    ];
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.contains("cookie: tab=one"))
            .count(),
        1
    );
    let file = stored_file(&dir);
    fs::File::open(&file)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(30 * 24))
        .unwrap();
    let restarted = origin.client(Cache::new(dir.path().into(), 4096));
    assert_eq!(
        fetch(&restarted, origin.request("map.swf?v=1"))
            .await
            .unwrap(),
        b"first"
    );
    assert!(age(&file) < super::DAY);
    for version in [2, 2, 3, 3] {
        let bytes = fetch(&restarted, origin.request(&format!("map.swf?v={version}")))
            .await
            .unwrap();
        assert_eq!(
            bytes,
            if version == 3 { "updated" } else { "first" }.as_bytes()
        );
    }
    for version in [2, 3] {
        let request = origin.requests.try_recv().unwrap();
        assert!(request.contains(&format!("map.swf?v={version} ")));
        assert!(request.contains("if-none-match: \"v1\""));
    }
}

#[tokio::test]
async fn map_reloads_use_the_cache_unless_another_download_is_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().into(), 4096);
    let origin = Origin::new([
        ok(PUBLIC, "first"),
        format!("304 Not Modified\r\n{PUBLIC}\r\n"),
        ok(PUBLIC, "fresh"),
    ])
    .await;
    let net = origin.client(cache.clone());
    let original = || origin.request("maps/town.swf?v=1");
    let reload = origin.request("maps/town.swf?0.54321&v=1");
    fetch(&net, reload).await.unwrap();
    assert_eq!(fetch(&net, original()).await.unwrap(), b"first");

    let _stalled = cache.lookup(&original()).await.unwrap();
    let reload = origin.request("maps/town.swf?0.12345&v=1");
    let bytes = tokio::time::timeout(Duration::from_secs(2), fetch(&net, reload))
        .await
        .expect("the retry waited for the original map")
        .unwrap();
    assert_eq!(bytes, b"fresh");
}

#[tokio::test]
async fn a_shared_map_download_does_not_use_up_the_next_tabs_header_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().into(), 4096);
    let mut origin = Origin::new([ok(PUBLIC, "town")]).await;
    let net = origin.client(cache.clone());
    let request = || origin.request("maps/town.swf");
    fetch(&net, request()).await.unwrap();
    let second = origin.client(cache.clone());
    let (slot, _) = cache.lookup(&request()).await.unwrap();
    tokio::time::pause();
    let head = second.fetch_with_header_timeout(request(), Some(Duration::from_secs(4)));
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    tokio::task::yield_now().await;
    drop(slot);
    let body = head.await.unwrap().body;
    assert_eq!(body.next_chunk().await.unwrap().unwrap(), b"town");
    assert!(origin.requests.try_recv().is_ok());
    assert!(origin.requests.try_recv().is_err());
}

#[tokio::test]
async fn a_waiting_tab_retries_an_interrupted_download() {
    let dir = tempfile::tempdir().unwrap();
    let origin = Origin::new([
        format!("200 OK\r\n{SWF}{PUBLIC}Content-Length: 50\r\n\r\npartial"),
        ok(PUBLIC, "complete"),
    ])
    .await;
    let cache = Cache::new(dir.path().into(), 4096);
    let a = origin.client(cache.clone());
    let b = origin.client(cache);
    let results = tokio::join!(
        fetch(&a, origin.request("map.swf")),
        fetch(&b, origin.request("map.swf")),
    );
    let ((Ok(bytes), Err(_)) | (Err(_), Ok(bytes))) = results else {
        panic!("expected one interrupted download and one successful retry");
    };
    assert_eq!(bytes, b"complete");
    assert_eq!(
        fetch(&a, origin.request("map.swf")).await.unwrap(),
        b"complete"
    );
}

#[tokio::test]
async fn rejects_private_expired_and_corrupt_swfs() {
    let dir = tempfile::tempdir().unwrap();
    let mut origin = Origin::new([
        ok(&format!("{PUBLIC}Cache-Control: private\r\n"), "private"),
        ok(&format!("{PUBLIC}Vary: Cookie\r\n"), "varies"),
        ok(&format!("{PUBLIC}Age: 2678400\r\n"), "expired"),
        ok(PUBLIC, "complete"),
        ok(PUBLIC, "repaired"),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    let get = || fetch(&net, origin.request("map.swf"));
    assert_eq!(get().await.unwrap(), b"private");
    assert_eq!(get().await.unwrap(), b"varies");
    assert_eq!(get().await.unwrap(), b"expired");
    assert_eq!(get().await.unwrap(), b"complete");
    assert_eq!(get().await.unwrap(), b"complete");
    let path = stored_file(&dir);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .write_all(b"x")
        .unwrap();
    let restarted = origin.client(Cache::new(dir.path().into(), 4096));
    assert_eq!(
        fetch(&restarted, origin.request("map.swf")).await.unwrap(),
        b"repaired"
    );
    for index in 0..5 {
        assert_eq!(
            origin
                .requests
                .try_recv()
                .unwrap()
                .contains("if-none-match"),
            index == 3
        );
    }
}

#[tokio::test]
async fn cleans_up_unused_files_even_below_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let unused = dir.path().join("unused.entry");
    let partial = dir.path().join("abandoned.part");
    for (path, days) in [(&unused, 32), (&partial, 2)] {
        fs::File::create(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_hours(days * 24))
            .unwrap();
    }
    let origin = Origin::new([ok(PUBLIC, "asset")]).await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    fetch(&net, origin.request("map.swf")).await.unwrap();
    assert!(!unused.exists());
    assert!(!partial.exists());
}

#[tokio::test]
async fn tabs_share_downloads_without_a_writable_cache_directory() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let origin = Origin::new([ok(PUBLIC, "first")]).await;
    let cache = Cache::new(file.path().into(), 4096);
    for net in [origin.client(cache.clone()), origin.client(cache)] {
        assert_eq!(
            fetch(&net, origin.request("map.swf")).await.unwrap(),
            b"first"
        );
    }
}

#[tokio::test]
async fn retries_a_temporary_failure_with_the_original_validator() {
    let dir = tempfile::tempdir().unwrap();
    let mut origin = Origin::new([
        ok(PUBLIC, "first"),
        "503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".into(),
        "304 Not Modified\r\nETag: \"v1\"\r\n\r\n".into(),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    fetch(&net, origin.request("map.swf?v=1")).await.unwrap();
    let request = || origin.request("map.swf?v=2");
    assert_eq!(net.fetch(request()).await.unwrap().status, 503);
    for _ in 0..2 {
        assert_eq!(fetch(&net, request()).await.unwrap(), b"first");
    }
    origin.requests.try_recv().unwrap();
    for _ in 0..2 {
        assert!(
            origin
                .requests
                .try_recv()
                .unwrap()
                .contains("if-none-match: \"v1\"")
        );
    }
}

#[tokio::test]
async fn evicts_oldest_files_first_at_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old.entry");
    let recent = dir.path().join("recent.entry");
    for (path, days) in [(&old, 10), (&recent, 1)] {
        let mut file = fs::File::create(path).unwrap();
        file.write_all(&[0; 1024]).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_hours(24 * days))
            .unwrap();
    }
    let origin = Origin::new([ok(PUBLIC, "asset")]).await;
    let net = origin.client(Cache::new(dir.path().into(), 2048));
    for _ in 0..2 {
        assert_eq!(
            fetch(&net, origin.request("map.swf")).await.unwrap(),
            b"asset"
        );
    }
    assert!(!old.exists());
    assert!(recent.exists());
}

#[tokio::test]
async fn bypasses_the_cache_for_apis_and_requests_with_custom_headers() {
    let dir = tempfile::tempdir().unwrap();
    let origin = Origin::new([
        ok(PUBLIC, "one"),
        ok(PUBLIC, "two"),
        ok(PUBLIC, "three"),
        ok(PUBLIC, "four"),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    for expected in ["one", "two"] {
        let mut request = origin.request("map.swf");
        request.url.set_path("/game/api/map.swf");
        assert_eq!(fetch(&net, request).await.unwrap(), expected.as_bytes());
    }
    let request = || origin.request("map.swf");
    assert_eq!(fetch(&net, request()).await.unwrap(), b"three");
    let mut custom = request();
    custom.headers.push(("Range".into(), "bytes=0-3".into()));
    assert_eq!(fetch(&net, custom).await.unwrap(), b"four");
    assert_eq!(fetch(&net, request()).await.unwrap(), b"three");
}

#[tokio::test]
async fn revalidating_unchanged_content_does_not_rewrite_the_file() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let origin = Origin::new([
        ok(PUBLIC, "same"),
        format!("304 Not Modified\r\n{PUBLIC}\r\n"),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    for _ in 0..2 {
        assert_eq!(
            fetch(&net, origin.request("map.swf?v=1")).await.unwrap(),
            b"same"
        );
    }
    let path = stored_file(&dir);
    let before = path.metadata().unwrap();
    for _ in 0..2 {
        assert_eq!(
            fetch(&net, origin.request("map.swf?v=2")).await.unwrap(),
            b"same"
        );
    }
    let after = path.metadata().unwrap();
    assert_eq!(before.ino(), after.ino());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
}

#[tokio::test]
async fn memory_evicts_the_least_recently_used_bytes_across_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().into(), 4096);
    cache.memory.lock().unwrap().limit = 9;
    let origin = Origin::new(["aaa", "bbbb", "ccccc", "back"].map(|s| ok(PUBLIC, s))).await;
    let a = origin.client(cache.clone());
    let b = origin.client(cache);
    for (net, name, expected) in [
        (&a, "a.swf", "aaa"),
        (&a, "b.swf", "bbbb"),
        (&b, "b.swf", "bbbb"),
        (&b, "a.swf", "aaa"),
        (&a, "c.swf", "ccccc"),
        (&b, "c.swf", "ccccc"),
    ] {
        assert_eq!(
            fetch(net, origin.request(name)).await.unwrap(),
            expected.as_bytes()
        );
    }
    for item in fs::read_dir(dir.path()).unwrap() {
        fs::remove_file(item.unwrap().path()).unwrap();
    }
    assert_eq!(fetch(&b, origin.request("a.swf")).await.unwrap(), b"aaa");
    assert_eq!(fetch(&b, origin.request("c.swf")).await.unwrap(), b"ccccc");
    assert_eq!(fetch(&b, origin.request("b.swf")).await.unwrap(), b"back");
}

#[tokio::test]
async fn new_assets_persist_after_eviction_without_restarting() {
    let dir = tempfile::tempdir().unwrap();
    let first = "a".repeat(600);
    let second = "b".repeat(600);
    let origin = Origin::new([ok(PUBLIC, &first), ok(PUBLIC, &second), ok(PUBLIC, "new")]).await;
    let net = origin.client(Cache::new(dir.path().into(), 1024));
    for (asset, body) in [("a.swf", &first), ("b.swf", &second)] {
        for _ in 0..2 {
            assert_eq!(
                fetch(&net, origin.request(asset)).await.unwrap(),
                body.as_bytes()
            );
        }
    }
    let restarted = origin.client(Cache::new(dir.path().into(), 1024));
    assert_eq!(
        fetch(&restarted, origin.request("b.swf")).await.unwrap(),
        second.as_bytes()
    );
    assert_eq!(
        fetch(&restarted, origin.request("a.swf")).await.unwrap(),
        b"new"
    );
}

#[tokio::test]
async fn replacing_a_file_at_capacity_keeps_unrelated_assets() {
    let dir = tempfile::tempdir().unwrap();
    let map = "m".repeat(600);
    let updated = "u".repeat(600);
    let origin = Origin::new([
        ok(PUBLIC, "title"),
        ok(PUBLIC, &map),
        ok(&PUBLIC.replace("v1", "v2"), &updated),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 1300));
    for asset in ["title.swf", "map.swf?v=1", "map.swf?v=2"] {
        for _ in 0..2 {
            fetch(&net, origin.request(asset)).await.unwrap();
        }
    }
    let restarted = origin.client(Cache::new(dir.path().into(), 1300));
    assert_eq!(
        fetch(&restarted, origin.request("title.swf"))
            .await
            .unwrap(),
        b"title"
    );
    assert_eq!(
        fetch(&restarted, origin.request("map.swf?v=2"))
            .await
            .unwrap(),
        updated.as_bytes()
    );
}

#[tokio::test]
async fn revalidations_do_not_postpone_daily_disk_touches() {
    let dir = tempfile::tempdir().unwrap();
    let origin = Origin::new([
        ok(PUBLIC, "same"),
        format!("304 Not Modified\r\n{PUBLIC}\r\n"),
        format!("304 Not Modified\r\n{PUBLIC}\r\n"),
    ])
    .await;
    let net = origin.client(Cache::new(dir.path().into(), 4096));
    for _ in 0..2 {
        fetch(&net, origin.request("game.swf?ver=1")).await.unwrap();
    }
    let path = stored_file(&dir);
    fs::File::open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(26))
        .unwrap();
    for version in [2, 3] {
        tokio::time::pause();
        tokio::time::advance(Duration::from_hours(13)).await;
        tokio::time::resume();
        let request = origin.request(&format!("game.swf?ver={version}"));
        assert_eq!(fetch(&net, request).await.unwrap(), b"same");
    }
    assert!(age(&path) < super::DAY);
}

#[tokio::test]
async fn running_copies_share_one_disk_limit_and_transfer_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let large = "x".repeat(600);
    let origin = Origin::new([
        ok("", "probe"),
        ok("", "probe"),
        ok(PUBLIC, &large),
        ok(PUBLIC, &large),
        ok(PUBLIC, &large),
    ])
    .await;
    let client = || origin.client(Cache::new(dir.path().into(), 1024));
    let a = client();
    let b = client();
    for net in [&a, &b] {
        fetch(net, origin.request("probe.swf")).await.unwrap();
    }
    for (net, name) in [(&a, "one.swf"), (&b, "two.swf")] {
        for _ in 0..2 {
            assert_eq!(
                fetch(net, origin.request(name)).await.unwrap(),
                large.as_bytes()
            );
        }
    }
    let stored = || {
        fs::read_dir(dir.path())
            .unwrap()
            .map(|f| f.unwrap().metadata().unwrap().len())
            .sum::<u64>()
    };
    assert!(stored() <= 1024);
    assert_eq!(
        fetch(&b, origin.request("one.swf")).await.unwrap(),
        large.as_bytes()
    );
    drop(a);
    for net in [&b, &b, &client()] {
        assert_eq!(
            fetch(net, origin.request("three.swf")).await.unwrap(),
            large.as_bytes()
        );
    }
    assert!(stored() <= 1024);
}
