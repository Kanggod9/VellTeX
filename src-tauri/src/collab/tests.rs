//! Several members of one project in one process, connected directly over this computer's
//! network interfaces (relay off), exercising the whole path: invites, admission, text and binary
//! sync, read-only members, the mesh while the host is offline, co-hosts, removal with a new
//! project key, the sync modes, files deleted while a project was closed, refusals, restarts with
//! the relay off, and what a removal leaves behind (records, proof for out-of-date members,
//! copies the host had deleted).

use super::proto::{RelayChoice, Ticket};
use super::roster::{CoHostPerms, MemberRole, SyncMode, ViewerPerms};
use super::session::{Link, Status, LIST_WAIT};
use super::*;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// One folder for every test's sessions (each session has its own subfolder).
fn base(name: &str) -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let collab = DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("vt-collab-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("collab")
    });
    *store::TEST_DIR.lock() = Some(collab.clone());
    let d = collab.parent().unwrap().join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        if t.elapsed() > Duration::from_secs(45) {
            panic!("timed out waiting until {what}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// One member's computer (its own record of removals).
fn manager() -> Manager {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let removals = store::collab_dir().join(format!("removed-{n}.json"));
    Manager { use_trash: false, removals: Some(removals), ..Default::default() }
}

fn port(m: &Manager, root: &Path) -> u16 {
    m.running(root).expect("running").endpoint.bound_sockets().into_iter().find(|a| a.is_ipv4()).expect("an IPv4 socket").port()
}

fn connected(m: &Manager, root: &Path, id: &str) -> bool {
    m.running(root).is_some_and(|s| s.peers.lock().contains_key(id))
}

fn st(m: &Manager, root: &Path) -> Status {
    m.status(root).expect("running")
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn has(log: &[Entry], name: &str, action: &str, path: Option<&str>) -> bool {
    log.iter().any(|e| e.name == name && e.action == action && e.path.as_deref() == path)
}

fn project(root: &Path) {
    std::fs::create_dir_all(root.join("fig")).unwrap();
    std::fs::write(root.join("main.tex"), "\\documentclass{article}\n\\begin{document}\nHello.\n\\end{document}\n").unwrap();
    std::fs::write(root.join("notes.tex"), "Notes.\n").unwrap();
    std::fs::write(root.join("main.aux"), "build file, not shared").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_binary_requests_follow_edits_and_stop_with_the_peer() {
    let dir = base("queued");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let (host, editor) = (manager(), manager());
    let owner = host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let root = editor.join(&link, "Bo", &dir.join("editor")).await.unwrap();
    let session = editor.running(&root).unwrap();
    wait_until("the host is connected", || connected(&editor, &root, &owner.my_id)).await;
    let slots = session.peers.lock()[&owner.my_id].fetch_slots.clone();
    let limit = slots.available_permits();
    assert!(limit > 0);
    let held = slots.acquire_many(limit as u32).await.unwrap();
    let relative = "fig/picture.png";
    let old = blob(321, 2048);
    let new = blob(322, 2048);
    std::fs::write(hroot.join(relative), &old).unwrap();
    wait_until("the first download is queued", || session.inflight.lock().contains(blake3::hash(&old).as_bytes())).await;
    let other = "fig/other.png";
    std::fs::write(hroot.join(other), &old).unwrap();
    wait_until("another path refers to the same binary", || {
        session.core.lock().blob_ref(other).is_some_and(|(h, _)| &h == blake3::hash(&old).as_bytes())
    }).await;
    std::fs::write(hroot.join(relative), &new).unwrap();
    wait_until("the replacement is queued", || session.inflight.lock().contains(blake3::hash(&new).as_bytes())).await;
    assert!(!root.join(relative).exists());
    drop(held);
    wait_until("both paths have their current content", || {
        session.inflight.lock().is_empty()
            && std::fs::read(root.join(relative)).ok().as_ref() == Some(&new)
            && std::fs::read(root.join(other)).ok().as_ref() == Some(&old)
    }).await;
    assert_eq!(slots.available_permits(), limit);

    let held = slots.acquire_many(limit as u32).await.unwrap();
    std::fs::write(hroot.join("fig/queued.png"), blob(323, 2048)).unwrap();
    wait_until("a request is waiting to stop", || !session.inflight.lock().is_empty()).await;
    editor.stop(&root, false).await.unwrap();
    assert!(slots.is_closed());
    drop(held);
    wait_until("no requests remain after stop", || session.inflight.lock().is_empty()).await;
    host.stop(&hroot, false).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_path_is_not_lost_during_a_download_notification() {
    // Insert the next remote update at the exact point where a successful
    // download has written its paths but the caller has not yet returned.
    #[derive(Default)]
    struct OnWrite(Mutex<Option<Box<dyn FnOnce() + Send>>>);
    impl Events for OnWrite {
        fn doc_update(&self, _: &str, _: &[u8]) {}
        fn changed(&self, _: &str) {}
        fn activity(&self, _: &str, _: &[Entry]) {}
        fn awareness(&self, _: &str, _: &[u8]) {}
        fn text_written(&self, _: &str, _: &super::core::Written) {}
        fn wiped(&self, _: &str, _: &str, _: bool) {}
        fn files_written(&self, _: &str, paths: &[String]) {
            if paths.iter().any(|p| p == "fig/first.png") {
                let callback = self.0.lock().take();
                if let Some(callback) = callback {
                    callback();
                }
            }
        }
    }
    let dir = base("notify-download");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let (host, editor) = (manager(), manager());
    let listener = Arc::new(OnWrite::default());
    editor.set_events(listener.clone());
    let owner = host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let root = editor.join(&link, "Bo", &dir.join("editor")).await.unwrap();
    wait_until("host connected", || connected(&editor, &root, &owner.my_id)).await;
    let session = editor.running(&root).unwrap();
    let source = dir.join("other");
    std::fs::create_dir_all(source.join("fig")).unwrap();
    let data = blob(447, 2048);
    let hash = *blake3::hash(&data).as_bytes();
    let second = "fig/second.png";
    let mut other = super::core::Core::new(&source, None).unwrap();
    std::fs::write(source.join(second), &data).unwrap();
    let update = other.ingest_path(second).update.unwrap();
    let weak = Arc::downgrade(&session);
    let (tx, rx) = tokio::sync::oneshot::channel();
    *listener.0.lock() = Some(Box::new(move || {
        let s = weak.upgrade().unwrap();
        let fx = s.core.lock().apply_update(&update, "peer:second").unwrap();
        let busy = s.inflight.lock().contains(&hash);
        for (h, path) in &fx.need_blobs {
            s.spawn_fetch(*h, path.clone(), None);
        }
        tx.send((busy, fx.need_blobs)).unwrap();
    }));
    std::fs::write(hroot.join("fig/first.png"), &data).unwrap();
    let (busy, requests) = tokio::time::timeout(Duration::from_secs(45), rx).await.unwrap().unwrap();
    assert_eq!(requests, [(hash, second.into())]);
    assert!(!busy, "completed request still suppresses the new path");
    wait_until("second copy arrives", || std::fs::read(root.join(second)).ok().as_ref() == Some(&data)).await;
    assert_eq!(std::fs::read(root.join("fig/first.png")).unwrap(), data);
    editor.stop(&root, false).await.unwrap();
    host.stop(&hroot, false).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_download_can_use_a_peer_that_joins_later() {
    let dir = base("late-peer");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let (host, editor, other) = (manager(), manager(), manager());
    let owner = host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let root = editor.join(&link, "Bo", &dir.join("editor")).await.unwrap();
    let session = editor.running(&root).unwrap();
    wait_until("the host is connected", || connected(&editor, &root, &owner.my_id)).await;
    let slots = session.peers.lock()[&owner.my_id].fetch_slots.clone();
    let _busy = slots.acquire_many(slots.available_permits() as u32).await.unwrap();
    let refs = std::sync::Arc::strong_count(&slots);
    let data = blob(436, 2048);
    let file = "fig/late.png";
    std::fs::write(hroot.join(file), &data).unwrap();
    wait_until("the download is waiting for a host slot", || {
        std::sync::Arc::strong_count(&slots) > refs && session.inflight.lock().contains(blake3::hash(&data).as_bytes())
    }).await;
    let third = other.join(&link, "Cy", &dir.join("other")).await.unwrap();
    let members = [(&host, &hroot), (&editor, &root), (&other, &third)];
    wait_until("the new peer joins the mesh and obtains the file", || {
        all_linked(&members) && std::fs::read(third.join(file)).ok().as_ref() == Some(&data)
    }).await;
    wait_until("the new peer serves the queued request", || {
        std::fs::read(root.join(file)).ok().as_ref() == Some(&data)
    }).await;
    assert_eq!(slots.available_permits(), 0);
    assert!(!slots.is_closed());
    for (member, path) in members {
        member.stop(path, false).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_downloads_use_another_available_mesh_peer() {
    let dir = base("busy-peer");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let (host, editor, other) = (manager(), manager(), manager());
    let owner = host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let root = editor.join(&link, "Bo", &dir.join("editor")).await.unwrap();
    let third = other.join(&link, "Cy", &dir.join("other")).await.unwrap();
    let members = [(&host, &hroot), (&editor, &root), (&other, &third)];
    wait_until("mesh before transfer", || all_linked(&members)).await;
    let session = editor.running(&root).unwrap();
    let cy = st(&other, &third).my_id;
    let host_slots = session.peers.lock()[&owner.my_id].fetch_slots.clone();
    let other_slots = session.peers.lock()[&cy].fetch_slots.clone();
    let _busy = host_slots.acquire_many(host_slots.available_permits() as u32).await.unwrap();
    let held = other_slots.acquire_many(other_slots.available_permits() as u32).await.unwrap();
    let data = blob(435, 2048);
    let file = "fig/image.png";
    std::fs::write(hroot.join(file), &data).unwrap();
    wait_until("one editor has a copy and the other is queued", || {
        !session.inflight.lock().is_empty() && std::fs::read(third.join(file)).ok().as_ref() == Some(&data)
    }).await;
    assert!(!root.join(file).exists());
    drop(held);
    wait_until("a free peer serves the file while the host remains busy", || {
        std::fs::read(root.join(file)).ok().as_ref() == Some(&data)
    }).await;
    assert_eq!(host_slots.available_permits(), 0);

    // This time Cy is reachable but initially has no copy. Bo must try Cy
    // again after a missing reply, even with no change in connections.
    let third_session = other.running(&third).unwrap();
    wait_until("the previous transfers have released their slots", || {
        session.inflight.lock().is_empty() && third_session.inflight.lock().is_empty()
    }).await;
    let third_host_slots = third_session.peers.lock()[&owner.my_id].fetch_slots.clone();
    let held = third_host_slots.acquire_many(third_host_slots.available_permits() as u32).await.unwrap();
    let next = "fig/next.png";
    let bytes = blob(437, 4096);
    let hash = *blake3::hash(&bytes).as_bytes();
    let refs = std::sync::Arc::strong_count(&host_slots);
    std::fs::write(hroot.join(next), &bytes).unwrap();
    wait_until("both editors are waiting on a busy host after a missing reply", || {
        session.inflight.lock().contains(&hash)
            && third_session.inflight.lock().contains(&hash)
            && std::sync::Arc::strong_count(&host_slots) > refs
            && other_slots.available_permits() > 0
    }).await;
    assert!(!root.join(next).exists() && !third.join(next).exists());
    drop(held);
    wait_until("both copies arrive through the newly supplied peer", || {
        [&root, &third].iter().all(|p| std::fs::read(p.join(next)).ok().as_ref() == Some(&bytes))
    }).await;
    assert!(!host_slots.is_closed());
    assert_eq!(host_slots.available_permits(), 0);
    for (member, path) in members {
        member.stop(path, false).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mesh_viewers_cohosts_and_removal() {
    let dir = base("mesh");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let png: Vec<u8> = (0..5000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(hroot.join("fig/plot.png"), &png).unwrap();
    let mut meta = crate::project::detect_meta(&hroot);
    meta.engine = "xelatex".into();
    meta.shell_escape = true;
    crate::project::write_meta(&hroot, &meta).unwrap();

    let host = manager();
    let s = host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    assert_eq!((s.my_role, s.key_exchange, s.key_epoch, s.mode), ("host", "X25519MLKEM768", 1, SyncMode::Mesh));
    let editor_link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let viewer_link = host.invite(&hroot, MemberRole::Viewer).await.unwrap();

    // A link with the wrong handshake key is refused at once; nothing is left behind.
    let mut forged = Ticket::decode(&editor_link).unwrap();
    forged.handshake = crypto::random();
    let stranger = manager();
    let t0 = Instant::now();
    let err = stranger.join(&forged.encode(), "Eve", &dir.join("stranger")).await.expect_err("wrong key").to_string();
    assert!(err.contains("wrong key"), "{err}");
    assert!(t0.elapsed() < Duration::from_secs(20));
    assert_eq!(std::fs::read_dir(dir.join("stranger")).map(|d| d.count()).unwrap_or(0), 0);

    // A peer that offers only classical key exchange (X25519) cannot complete the handshake.
    {
        use iroh::endpoint::presets;
        let mut classic = rustls::crypto::aws_lc_rs::default_provider();
        classic.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
        let ep = iroh::Endpoint::builder(presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .crypto_provider(std::sync::Arc::new(classic))
            .alpns(vec![proto::ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let addr = Ticket::decode(&editor_link).unwrap().entry[0].clone();
        // The TLS handshake completes (relay servers need X25519), but the host closes the
        // connection at once, before anything is exchanged.
        let c = tokio::time::timeout(Duration::from_secs(20), ep.connect(addr, proto::ALPN)).await.unwrap().unwrap();
        assert_eq!(crypto::negotiated_group(&c), Some(rustls::NamedGroup::X25519));
        let closed = tokio::time::timeout(Duration::from_secs(20), c.closed()).await.unwrap();
        match closed {
            iroh::endpoint::ConnectionError::ApplicationClosed(a) => assert_eq!(a.error_code, iroh::endpoint::VarInt::from_u32(6)),
            other => panic!("expected the host to close the connection, got {other:?}"),
        }
        ep.close().await;
    }

    // An editor joins.
    let ed = manager();
    let eroot = ed.join(&editor_link, "Bo", &dir.join("bo")).await.unwrap();
    assert_eq!(text(&eroot.join("main.tex")), text(&hroot.join("main.tex")));
    assert!(!eroot.join("main.aux").exists(), "build files are not shared");
    let em = crate::project::read_meta(&eroot);
    assert_eq!(em.engine, "xelatex");
    assert!(!em.shell_escape, "shell-escape is never taken over");
    wait_until("the figure reaches Bo", || std::fs::read(eroot.join("fig/plot.png")).ok().as_deref() == Some(&png[..])).await;
    let es = st(&ed, &eroot);
    assert_eq!((es.my_role, es.key_epoch, es.host_name.as_str()), ("editor", 1, "Ann"));

    // A read-only member joins: it gets the files, cannot change them, and by default sees
    // neither the member list nor the activity record.
    let vw = manager();
    let vroot = vw.join(&viewer_link, "Cy", &dir.join("cy")).await.unwrap();
    let vs = st(&vw, &vroot);
    assert_eq!(vs.my_role, "viewer");
    assert!(vs.members.is_none() && !vs.can_see_activity);
    assert!(vw.activity(&vroot).is_empty());
    assert_eq!(text(&vroot.join("main.tex")), text(&hroot.join("main.tex")));
    let vsess = vw.running(&vroot).unwrap();
    let state = vsess.core.lock().full_state();
    assert!(vsess.push_local(&state).is_err(), "read-only members cannot push edits");
    std::fs::write(vroot.join("notes.tex"), "changed by the read-only member\n").unwrap();
    wait_until("the read-only copy is put back", || text(&vroot.join("notes.tex")) == "Notes.\n").await;
    assert_eq!(text(&hroot.join("notes.tex")), "Notes.\n");

    // Bo edits; everyone gets it.
    std::fs::write(eroot.join("main.tex"), text(&eroot.join("main.tex")).replace("Hello.", "Hello from Bo.")).unwrap();
    wait_until("Ann and Cy have Bo's edit", || text(&hroot.join("main.tex")).contains("Hello from Bo.") && text(&vroot.join("main.tex")).contains("Hello from Bo.")).await;

    // A second editor joins; then the host goes offline and the editors keep syncing directly.
    let fe = manager();
    let froot = fe.join(&editor_link, "Di", &dir.join("di")).await.unwrap();
    let (bo_id, di_id) = (st(&ed, &eroot).my_id, st(&fe, &froot).my_id);
    wait_until("Bo and Di are connected directly", || {
        st(&fe, &froot).members.unwrap_or_default().iter().any(|m| m.id == bo_id && m.online) && ed.running(&eroot).unwrap().status().peers_online >= 2
    })
    .await;
    host.stop(&hroot, false).await.unwrap();
    std::fs::write(eroot.join("notes.tex"), "Notes.\nWritten while Ann is away.\n").unwrap();
    wait_until("Di has Bo's edit without the host", || text(&froot.join("notes.tex")).contains("while Ann is away")).await;
    host.resume(&hroot).await.unwrap();
    wait_until("Ann catches up after coming back", || text(&hroot.join("notes.tex")).contains("while Ann is away")).await;

    // Activity: each member's own operations, signed by it and merged everywhere.
    wait_until("the records are merged", || {
        let a = host.activity(&hroot);
        has(&a, "Ann", "shared", None)
            && has(&a, "Ann", "admitted", None)
            && has(&a, "Bo", "edited", Some("main.tex"))
            && has(&a, "Bo", "edited", Some("notes.tex"))
            && has(&a, "Ann", "online", None)
            && has(&fe.activity(&froot), "Bo", "edited", Some("notes.tex"))
    })
    .await;
    assert!(vw.activity(&vroot).is_empty(), "still hidden from read-only members");
    host.set_viewer_perms(&hroot, ViewerPerms { activity: true, members: true }).unwrap();
    wait_until("Cy may now see the record and the members", || {
        let s = st(&vw, &vroot);
        s.can_see_activity && s.members.is_some() && has(&vw.activity(&vroot), "Bo", "edited", Some("main.tex"))
    })
    .await;

    // Cy becomes an editor (gets the member list and can write), then read-only again.
    let cy_id = st(&vw, &vroot).my_id;
    host.set_role(&hroot, &cy_id, MemberRole::Editor).unwrap();
    wait_until("Cy can edit", || st(&vw, &vroot).my_role == "editor").await;
    // (Cy edits the text it has: Bo's edit reaches Cy through Ann, who was offline.)
    wait_until("Cy has Bo's edit", || text(&vroot.join("notes.tex")).contains("while Ann is away")).await;
    std::fs::write(vroot.join("notes.tex"), "Notes.\nWritten while Ann is away.\nCy was here.\n").unwrap();
    wait_until("Cy's edit arrives", || text(&hroot.join("notes.tex")).contains("Cy was here.")).await;
    host.set_role(&hroot, &cy_id, MemberRole::Viewer).unwrap();
    wait_until("Cy is read-only again", || st(&vw, &vroot).my_role == "viewer").await;
    assert!(vw.running(&vroot).unwrap().push_local(&state).is_err());

    // Ann makes Bo a co-host who may remove members; Bo removes Di.
    host.set_role(&hroot, &bo_id, MemberRole::CoHost).unwrap();
    let only_remove = CoHostPerms { invite: false, remove: true, roles: false };
    host.set_cohost_perms(&hroot, &bo_id, only_remove).unwrap();
    wait_until("Bo is a co-host", || {
        let s = st(&ed, &eroot);
        s.my_role == "coHost" && s.my_perms == only_remove
    })
    .await;
    assert!(ed.invite(&eroot, MemberRole::Editor).await.is_err(), "no invite permission");
    assert!(ed.set_mode(&eroot, SyncMode::HostOnly).is_err(), "only the host changes the mode");
    let err = ed.remove_member(&eroot, &di_id, true).expect_err("only the host deletes copies").to_string();
    assert!(err.contains("Only the host"), "{err}");
    let s = ed.remove_member(&eroot, &di_id, false).unwrap();
    assert_eq!(s.key_epoch, 2);
    wait_until("Di is removed", || matches!(st(&fe, &froot).link, Link::Removed { .. })).await;
    let Link::Removed { detail } = st(&fe, &froot).link else { unreachable!() };
    assert!(detail.contains("Bo removed you"), "{detail}");
    wait_until("everyone else has the new key", || st(&host, &hroot).key_epoch == 2 && st(&vw, &vroot).key_epoch == 2).await;
    assert_eq!(st(&fe, &froot).key_epoch, 1, "the removed member never gets the new key");
    std::fs::write(hroot.join("main.tex"), text(&hroot.join("main.tex")).replace("Hello from Bo.", "Hello after the removal.")).unwrap();
    wait_until("the new key carries edits", || text(&eroot.join("main.tex")).contains("after the removal") && text(&vroot.join("main.tex")).contains("after the removal")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!text(&froot.join("main.tex")).contains("after the removal"));
    // The old invite link no longer works for anyone.
    let late = manager();
    let mut old = Ticket::decode(&editor_link).unwrap();
    old.entry = vec![host.running(&hroot).unwrap().endpoint.addr()];
    let err = late.join(&old.encode(), "Ed", &dir.join("late")).await.expect_err("old link").to_string();
    assert!(err.contains("no longer valid"), "{err}");
    wait_until("the removal is recorded", || {
        host.activity(&hroot).iter().any(|e| e.name == "Bo" && e.action == "removed" && e.subject_name.as_deref() == Some("Di"))
    })
    .await;

    // Ann stops sharing for everyone; members keep their copies.
    host.stop(&hroot, true).await.unwrap();
    wait_until("members learn that sharing ended", || {
        matches!(st(&ed, &eroot).link, Link::Removed { .. }) && matches!(st(&vw, &vroot).link, Link::Removed { .. })
    })
    .await;
    let Link::Removed { detail } = st(&ed, &eroot).link else { unreachable!() };
    assert!(detail.contains("stopped sharing"), "{detail}");
    assert!(eroot.join("main.tex").exists());
    for (m, r) in [(&ed, &eroot), (&vw, &vroot), (&fe, &froot)] {
        m.stop(r, true).await.unwrap();
        assert!(!m.is_shared(r));
    }
    assert!(!host.is_shared(&hroot));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn modes_offline_deletions_and_leaving() {
    let dir = base("modes");
    let hroot = dir.join("host/Thesis");
    project(&hroot);
    std::fs::write(hroot.join("chapter.tex"), "A chapter.\n").unwrap();

    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::CoHosts).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let co = manager();
    let croot = co.join(&link, "Cy", &dir.join("cy")).await.unwrap();
    let cy = st(&co, &croot).my_id;
    host.set_role(&hroot, &cy, MemberRole::CoHost).unwrap();
    host.set_cohost_perms(&hroot, &cy, CoHostPerms { invite: true, remove: false, roles: true }).unwrap();
    wait_until("Cy is a co-host who may invite", || st(&co, &croot).my_perms.invite).await;
    // A co-host's invite link works (the invite secrets reached it).
    wait_until("the invite secrets reach Cy", || co.running(&croot).unwrap().invites.lock().is_some()).await;
    let clink = co.invite(&croot, MemberRole::Editor).await.unwrap();
    let ed = manager();
    let eroot = ed.join(&clink, "Bo", &dir.join("bo")).await.unwrap();
    assert_eq!(st(&ed, &eroot).my_role, "editor");
    wait_until("Ann knows Bo", || st(&host, &hroot).members.unwrap().iter().any(|m| m.name == "Bo")).await;

    // Through the host and co-hosts: Bo syncs through Cy while Ann is offline.
    host.stop(&hroot, false).await.unwrap();
    std::fs::write(eroot.join("chapter.tex"), "A chapter, revised by Bo.\n").unwrap();
    wait_until("Cy relays Bo's edit", || text(&croot.join("chapter.tex")).contains("revised by Bo")).await;
    host.resume(&hroot).await.unwrap();
    wait_until("Ann gets it on return", || text(&hroot.join("chapter.tex")).contains("revised by Bo")).await;

    // Through the host only: Bo and Cy stop talking to each other.
    host.set_mode(&hroot, SyncMode::HostOnly).unwrap();
    wait_until("Bo is connected to Ann only", || {
        let b = ed.running(&eroot).unwrap();
        let peers: Vec<String> = b.peers.lock().keys().cloned().collect();
        peers == vec![st(&host, &hroot).my_id] && st(&ed, &eroot).mode == SyncMode::HostOnly
    })
    .await;
    std::fs::write(eroot.join("notes.tex"), "Notes via the host.\n").unwrap();
    wait_until("the host relays to Cy", || text(&croot.join("notes.tex")) == "Notes via the host.\n").await;

    // Files deleted while the project was closed wait for a decision.
    ed.stop(&eroot, false).await.unwrap();
    std::fs::remove_file(eroot.join("chapter.tex")).unwrap();
    std::fs::remove_file(eroot.join("notes.tex")).unwrap();
    let s = ed.resume(&eroot).await.unwrap().unwrap();
    assert_eq!(s.pending_deletions, vec!["chapter.tex".to_string(), "notes.tex".to_string()]);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(hroot.join("chapter.tex").exists() && croot.join("notes.tex").exists(), "not deleted for everyone yet");
    ed.resolve_deletion(&eroot, "chapter.tex", true).unwrap();
    assert_eq!(text(&eroot.join("chapter.tex")), "A chapter, revised by Bo.\n");
    let s = ed.resolve_deletion(&eroot, "notes.tex", false).unwrap();
    assert!(s.pending_deletions.is_empty());
    wait_until("the deletion reaches everyone", || !hroot.join("notes.tex").exists() && !croot.join("notes.tex").exists()).await;
    wait_until("both decisions are recorded", || {
        let a = host.activity(&hroot);
        has(&a, "Bo", "restored", Some("chapter.tex")) && has(&a, "Bo", "deleted-offline", Some("notes.tex"))
    })
    .await;

    // Bo leaves: Ann takes Bo off the list (no ban: Bo could be invited again).
    ed.stop(&eroot, true).await.unwrap();
    wait_until("Bo is off the list", || !st(&host, &hroot).members.unwrap().iter().any(|m| m.name == "Bo")).await;
    assert!(has(&host.activity(&hroot), "Bo", "left", None));

    for (m, r) in [(&co, &croot), (&host, &hroot)] {
        m.stop(r, true).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarts_and_what_a_removal_leaves() {
    let dir = base("removal");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let vlink = host.invite(&hroot, MemberRole::Viewer).await.unwrap();
    let bo = manager();
    let broot = bo.join(&link, "Bo", &dir.join("bo")).await.unwrap();
    let di = manager();
    let droot = di.join(&link, "Di", &dir.join("di")).await.unwrap();
    let cy = manager();
    let croot = cy.join(&vlink, "Cy", &dir.join("cy")).await.unwrap();
    let (ann_id, bo_id, di_id, cy_id) = (st(&host, &hroot).my_id, st(&bo, &broot).my_id, st(&di, &droot).my_id, st(&cy, &croot).my_id);
    wait_until("Bo and Di are connected directly", || connected(&bo, &broot, &di_id) && connected(&di, &droot, &bo_id)).await;

    // With the relay off, everyone restarting at once still finds each other: each project keeps
    // its port, so the addresses the others saved stay right.
    let all = [(&host, &hroot), (&bo, &broot), (&di, &droot)];
    let before: Vec<u16> = all.iter().map(|(m, r)| port(m, r)).collect();
    for (m, r) in all {
        m.stop(r, false).await.unwrap();
    }
    for (m, r) in all {
        m.resume(r).await.unwrap();
    }
    let after: Vec<u16> = all.iter().map(|(m, r)| port(m, r)).collect();
    assert_eq!(before, after, "each project reopens on its own port");
    wait_until("everyone reconnects after the restart", || {
        connected(&bo, &broot, &ann_id) && connected(&di, &droot, &ann_id) && connected(&bo, &broot, &di_id)
    })
    .await;

    // Di is offline when Ann removes Bo; Ann then goes offline. Di comes back with an out-of-date
    // list and reaches only Bo: Bo's app refuses it and hands it the signed version that removed
    // Bo, so Di drops Bo from its list and takes nothing Bo wrote after the removal.
    di.stop(&droot, false).await.unwrap();
    host.remove_member(&hroot, &bo_id, false).unwrap();
    wait_until("Bo learns it was removed", || matches!(st(&bo, &broot).link, Link::Removed { .. })).await;
    let removed_version = st(&host, &hroot).roster_version;
    let fresh = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    host.stop(&hroot, false).await.unwrap();
    std::fs::write(broot.join("notes.tex"), "Written after the removal.\n").unwrap();
    di.resume(&droot).await.unwrap();
    wait_until("Di drops Bo from its list", || {
        let s = st(&di, &droot);
        s.roster_version == removed_version && s.members.unwrap_or_default().iter().all(|m| m.id != bo_id)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!text(&droot.join("notes.tex")).contains("after the removal"), "nothing from Bo after its removal");
    assert!(!connected(&di, &droot, &bo_id));
    // Bo's app keeps a record of the removal: a link from before it is refused at once (even a
    // co-host whose list is out of date would still accept it).
    let rec = store::removal(bo.removals.as_ref().unwrap(), &st(&bo, &broot).share_id).expect("recorded");
    assert!(rec.wipe.is_none() && broot.join("main.tex").exists(), "Bo keeps its copy");
    let err = bo.join(&link, "Bo", &dir.join("bo-again")).await.expect_err("a link from before the removal").to_string();
    assert!(err.contains("from before that"), "{err}");

    // Ann comes back and removes Di, who is online, and Cy, who is offline, and has both copies
    // deleted. Cy learns it (with the host's order) the next time it connects.
    host.resume(&hroot).await.unwrap();
    wait_until("Di is connected to Ann", || connected(&di, &droot, &ann_id)).await;
    cy.stop(&croot, false).await.unwrap();
    host.remove_member(&hroot, &di_id, true).unwrap();
    host.remove_member(&hroot, &cy_id, true).unwrap();
    cy.resume(&croot).await.unwrap();
    wait_until("both copies are deleted", || !droot.exists() && !croot.exists()).await;
    assert!(dir.join("di").exists() && dir.join("cy").exists(), "only the project folders");
    assert!(di.running(&droot).is_none() && cy.running(&croot).is_none());
    for (m, root) in [(&di, &droot), (&cy, &croot)] {
        let file = m.removals.as_ref().unwrap();
        wait_until("the deletion is recorded", || store::load_removals(file).iter().any(|r| r.root == root.to_string_lossy() && r.wiped)).await;
        assert!(SessionConfig::find(root).is_none(), "the session and its keys are gone too");
    }
    let err = di.join(&fresh, "Di", &dir.join("di")).await.expect_err("a link from before the removal").to_string();
    assert!(err.contains("from before that"), "{err}");
    wait_until("the deletions are recorded by the host", || {
        let a = host.activity(&hroot);
        ["Di", "Cy"].iter().all(|n| a.iter().any(|e| e.action == "removed" && e.subject_name.as_deref() == Some(n) && e.detail.as_deref() == Some("copy-deleted")))
    })
    .await;
    assert!(hroot.join("main.tex").exists(), "the host's project is untouched");

    // Ann invites Bo again with an ordinary new link (a co-host who may invite could too): Bo
    // joins as a new member (a new identity; the old one stays banned) and its old copy stays as
    // a plain local copy.
    let back = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let broot2 = bo.join(&back, "Bo", &dir.join("bo-again")).await.unwrap();
    let s = st(&bo, &broot2);
    assert_eq!(s.my_role, "editor");
    assert_ne!(s.my_id, bo_id, "a new member");
    assert_eq!(text(&broot2.join("main.tex")), text(&hroot.join("main.tex")));
    assert!(broot.join("notes.tex").exists() && !bo.is_shared(&broot), "the old copy is a plain local copy now");
    wait_until("Ann lists Bo again", || st(&host, &hroot).members.unwrap_or_default().iter().any(|m| m.id == s.my_id)).await;
    assert!(host.running(&hroot).unwrap().latest().unwrap().is_banned(&bo_id), "the old identity stays banned");
    std::fs::write(broot2.join("notes.tex"), "Bo is back.\n").unwrap();
    wait_until("Bo's edit arrives", || text(&hroot.join("notes.tex")) == "Bo is back.\n").await;
    assert!(store::removal(bo.removals.as_ref().unwrap(), &s.share_id).is_none(), "the record no longer blocks");

    // Bo, back, is made a co-host who may invite: its links bring removed members back too. Di,
    // whose copy was deleted, joins again into the same place.
    host.set_role(&hroot, &s.my_id, MemberRole::CoHost).unwrap();
    host.set_cohost_perms(&hroot, &s.my_id, CoHostPerms { invite: true, remove: false, roles: false }).unwrap();
    wait_until("Bo may invite", || st(&bo, &broot2).my_perms.invite).await;
    wait_until("the invite secrets reach Bo", || bo.running(&broot2).unwrap().invites.lock().is_some()).await;
    let blink = bo.invite(&broot2, MemberRole::Editor).await.unwrap();
    let droot2 = di.join(&blink, "Di", &dir.join("di")).await.unwrap();
    assert_eq!(droot2, droot, "the same folder as the deleted copy");
    assert_eq!(st(&di, &droot2).my_role, "editor");
    assert_eq!(text(&droot2.join("notes.tex")), "Bo is back.\n");
    // A deletion still on record (as if it had not finished) never takes the new copy.
    let file = di.removals.as_ref().unwrap();
    let mut recs = store::load_removals(file);
    recs.iter_mut().for_each(|r| r.wiped = false);
    std::fs::write(file, serde_json::to_string(&recs).unwrap()).unwrap();
    assert!(di.finish_pending_wipes().is_empty());
    assert!(droot2.join("main.tex").exists(), "the new copy stays");
    // Removed a second time (the same folder again): blocked again.
    let di2 = st(&di, &droot2).my_id;
    host.remove_member(&hroot, &di2, false).unwrap();
    wait_until("Di's app records the new removal", || store::removal(file, &s.share_id).is_some()).await;
    let err = di.join(&blink, "Di", &dir.join("di")).await.expect_err("a link from before the removal").to_string();
    assert!(err.contains("from before that"), "{err}");

    di.stop(&droot2, true).await.unwrap();
    bo.stop(&broot2, true).await.unwrap();
    host.stop(&hroot, true).await.unwrap();
}

/// Through n0's public relays: the invite carries only the host's relay address (no direct
/// addresses), so the first contact must go through the relay. Needs internet access, so it is
/// run by hand: `cargo test --lib collab::tests::through_the_public_relay -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn through_the_public_relay() {
    let dir = base("relay");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Public, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let mut t = Ticket::decode(&link).unwrap();
    for a in &mut t.entry {
        a.addrs.retain(|x| matches!(x, iroh::TransportAddr::Relay(_)));
    }
    assert!(t.entry[0].relay_urls().next().is_some(), "the host has a home relay");
    let ed = manager();
    let eroot = ed.join(&t.encode(), "Bo", &dir.join("bo")).await.unwrap();
    assert_eq!(text(&eroot.join("main.tex")), text(&hroot.join("main.tex")));
    std::fs::write(eroot.join("notes.tex"), "Through the relay.\n").unwrap();
    wait_until("the edit arrives", || text(&hroot.join("notes.tex")) == "Through the relay.\n").await;
    ed.stop(&eroot, true).await.unwrap();
    host.stop(&hroot, true).await.unwrap();
}


/// What a member's folder holds: shared path → BLAKE3 of the content.
fn snapshot(root: &Path) -> std::collections::BTreeMap<String, [u8; 32]> {
    files::scan(root)
        .into_iter()
        .map(|rel| {
            let h = *blake3::hash(&std::fs::read(root.join(&rel)).unwrap_or_default()).as_bytes();
            (rel, h)
        })
        .collect()
}

/// Whom each member is connected to: the host to everyone; editors to the host and each other
/// (read-only members connect to the host and co-hosts only, and show as online to the others
/// through presence, which needs a window).
fn all_linked(ms: &[(&Manager, &PathBuf)]) -> bool {
    ms.iter().all(|(m, r)| {
        let s = st(m, r);
        if s.my_role == "viewer" {
            return s.link == Link::Online;
        }
        s.members.is_none_or(|l| l.iter().filter(|x| s.my_role == "host" || x.role != "viewer").all(|x| x.online))
    })
}

async fn wait_long(what: &str, secs: u64, mut f: impl FnMut() -> bool) -> Duration {
    let t = Instant::now();
    while !f() {
        if t.elapsed() > Duration::from_secs(secs) {
            panic!("timed out after {secs} s waiting until {what}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    t.elapsed()
}

/// Type a line at the end of a shared text file the way the window's editor does: an update
/// from a mirror of the document, pushed as a local edit.
fn type_line(m: &Manager, root: &Path, path: &str, line: &str) {
    use yrs::updates::decoder::Decode;
    use yrs::{Doc, Map, Out, ReadTxn, Text, Transact, Update};
    let s = m.running(root).expect("running");
    let state = s.core.lock().full_state();
    let d = Doc::new();
    let files = d.get_or_insert_map("files");
    d.transact_mut().apply_update(Update::decode_v1(&state).unwrap()).unwrap();
    let before = d.transact().state_vector();
    {
        let mut txn = d.transact_mut();
        let Some(Out::YText(t)) = files.get(&txn, path) else { panic!("{path} is not a shared text") };
        let end = t.len(&txn);
        t.insert(&mut txn, end, line);
    }
    let update = d.transact().encode_state_as_update_v1(&before);
    s.push_local(&update).unwrap();
}

/// Deterministic filler bytes (incompressible enough to look like an image).
fn blob(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// Write a file, making its folders.
fn put(path: PathBuf, bytes: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn env_num(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// A large project and several members: joining, concurrent typing in one file, saves by other
/// programs, added and deleted files and figures, and a restart, with timings. Run by hand:
/// `cargo test --lib collab::tests::load_many_files_and_members -- --ignored --nocapture`
/// (VT_LOAD_TEXT, VT_LOAD_FIGS, VT_LOAD_EDITORS, VT_LOAD_VIEWERS scale it).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn load_many_files_and_members() {
    let n_text = env_num("VT_LOAD_TEXT", 600);
    let n_figs = env_num("VT_LOAD_FIGS", 60);
    let n_editors = env_num("VT_LOAD_EDITORS", 4);
    let n_viewers = env_num("VT_LOAD_VIEWERS", 2);
    let dir = base("load");
    let hroot = dir.join("host/Thesis");
    project(&hroot);
    let mut text_bytes = 0usize;
    for i in 0..n_text {
        let body: String = (0..60).map(|l| format!("Section {i}, line {l}: the quick brown fox jumps over the lazy dog.\n")).collect();
        text_bytes += body.len();
        put(hroot.join(format!("chapters/ch{:02}/sec{i:03}.tex", i / 40)), body);
    }
    let mut bin_bytes = 0usize;
    for i in 0..n_figs {
        let b = blob(i as u32, 200 * 1024);
        bin_bytes += b.len();
        std::fs::write(hroot.join(format!("fig/plot{i:02}.png")), b).unwrap();
    }
    for i in 0..4 {
        let b = blob(1000 + i, 8 * 1024 * 1024);
        bin_bytes += b.len();
        std::fs::write(hroot.join(format!("fig/scan{i}.pdf")), b).unwrap();
    }
    let big = blob(7, 40 * 1024 * 1024);
    bin_bytes += big.len();
    put(hroot.join("data/raw.bin"), &big);
    println!(
        "LOAD project: {} text files ({:.1} MB), {} binary files ({:.1} MB); {} editors + {} read-only members besides the host",
        n_text + 2,
        text_bytes as f64 / 1e6,
        n_figs + 5,
        bin_bytes as f64 / 1e6,
        n_editors,
        n_viewers
    );

    let host = manager();
    let t = Instant::now();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    println!("LOAD share: {:.2} s", t.elapsed().as_secs_f64());
    let elink = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let vlink = host.invite(&hroot, MemberRole::Viewer).await.unwrap();
    let want = snapshot(&hroot);

    // Members join one after another; each waits for the first sync, then for every file.
    let mut members: Vec<(Manager, PathBuf, String, bool)> = Vec::new();
    for i in 0..n_editors + n_viewers {
        let viewer = i >= n_editors;
        let m = manager();
        let name = if viewer { format!("Viewer{i}") } else { format!("Editor{i}") };
        let t = Instant::now();
        let root = m.join(if viewer { &vlink } else { &elink }, &name, &dir.join(format!("m{i}"))).await.unwrap();
        let joined = t.elapsed();
        let all = wait_long(&format!("{name} has every file"), 300, || snapshot(&root) == want).await;
        println!("LOAD join {name}: first sync {:.2} s, every file {:.2} s more", joined.as_secs_f64(), all.as_secs_f64());
        members.push((m, root, name, viewer));
    }
    let editors: Vec<&(Manager, PathBuf, String, bool)> = members.iter().filter(|m| !m.3).collect();
    let linked: Vec<(&Manager, &PathBuf)> = std::iter::once((&host, &hroot)).chain(members.iter().map(|(m, r, _, _)| (m, r))).collect();
    wait_long("everyone is connected", 120, || all_linked(&linked)).await;

    // Everyone with edit rights at once: typing in main.tex (as the editor does), saves of their
    // own sections by another program, new and deleted files, a new figure.
    let lines = 30;
    let t = Instant::now();
    let mut writers: Vec<(&Manager, PathBuf, String)> = vec![(&host, hroot.clone(), "Ann".to_string())];
    writers.extend(editors.iter().map(|(m, r, n, _)| (m, r.clone(), n.clone())));
    std::thread::scope(|scope| {
        let mut tasks = Vec::new();
        for (w, (m, root, name)) in writers.iter().enumerate() {
            let (m, root, name) = (*m, root.clone(), name.clone());
            tasks.push(scope.spawn(move || {
                for l in 0..lines {
                    type_line(m, &root, "main.tex", &format!("% {name} typed line {l}\n"));
                    std::thread::sleep(Duration::from_millis(15));
                }
                // Saves by another program: each writer rewrites ten sections of its own.
                for k in 0..10 {
                    let i = (w * 10 + k) % n_text;
                    let p = root.join(format!("chapters/ch{:02}/sec{i:03}.tex", i / 40));
                    let mut s = std::fs::read_to_string(&p).unwrap_or_default();
                    s.push_str(&format!("Added by {name} in an external editor.\n"));
                    std::fs::write(&p, s).unwrap();
                }
                for k in 0..5 {
                    put(root.join(format!("new/{name}-{k}.tex")), format!("New file {k} by {name}.\n"));
                }
                std::fs::write(root.join(format!("fig/{name}-new.png")), blob(5000 + w as u32, 1024 * 1024)).unwrap();
                for k in 0..3 {
                    let _ = std::fs::remove_file(root.join(format!("fig/plot{:02}.png", (w * 3 + k) % n_figs)));
                }
            }));
        }
        for t in tasks.drain(..) {
            t.join().unwrap();
        }
    });
    let typed = t.elapsed();
    let everyone: Vec<(&Manager, &PathBuf, &str)> =
        std::iter::once((&host, &hroot, "Ann")).chain(members.iter().map(|(m, r, n, _)| (m, r, n.as_str()))).collect();
    let converge = wait_long("every copy is the same", 300, || {
        let first = snapshot(&hroot);
        everyone.iter().all(|(_, r, _)| snapshot(r) == first)
    })
    .await;
    println!("LOAD concurrent work by {} members: {:.2} s; every copy identical {:.2} s later", writers.len(), typed.as_secs_f64(), converge.as_secs_f64());
    let main = text(&hroot.join("main.tex"));
    for (_, _, name) in &writers {
        let n = (0..lines).filter(|l| main.contains(&format!("% {name} typed line {l}\n"))).count();
        assert_eq!(n, lines, "every line {name} typed is in main.tex");
    }
    for (w, (_, _, name)) in writers.iter().enumerate() {
        let i = (w * 10) % n_text;
        let sec = text(&hroot.join(format!("chapters/ch{:02}/sec{i:03}.tex", i / 40)));
        assert!(sec.contains(&format!("Added by {name} in an external editor.")), "{name}'s external save arrived");
        assert!(hroot.join(format!("new/{name}-4.tex")).exists() && hroot.join(format!("fig/{name}-new.png")).exists());
    }
    let final_snap = snapshot(&hroot);
    println!("LOAD final project: {} shared files", final_snap.len());

    // Everyone restarts at once; each finds the others again on the same ports.
    let t = Instant::now();
    let mut slowest = (Duration::ZERO, "");
    for (m, r, name) in &everyone {
        let t = Instant::now();
        m.stop(r, false).await.unwrap();
        slowest = slowest.max((t.elapsed(), *name));
    }
    let stopped = t.elapsed();
    println!("LOAD slowest stop: {} {:.2} s", slowest.1, slowest.0.as_secs_f64());
    let t = Instant::now();
    for (m, r, _) in &everyone {
        m.resume(r).await.unwrap();
    }
    let resumed = t.elapsed();
    let back = wait_long("everyone is connected again", 180, || all_linked(&linked)).await;
    std::fs::write(hroot.join("notes.tex"), "After the restart.\n").unwrap();
    let after = wait_long("an edit after the restart reaches everyone", 120, || {
        everyone.iter().all(|(_, r, _)| text(&r.join("notes.tex")) == "After the restart.\n")
    })
    .await;
    println!(
        "LOAD restart of all {}: stop {:.2} s, resume {:.2} s, all connected {:.2} s, next edit everywhere {:.2} s",
        everyone.len(),
        stopped.as_secs_f64(),
        resumed.as_secs_f64(),
        back.as_secs_f64(),
        after.as_secs_f64()
    );
    for (m, r, _) in everyone.iter().rev() {
        m.stop(r, true).await.unwrap();
    }
}

/// Closing a project while a collaborator is unreachable (this computer keeps trying to reach
/// them) returns at once, and the project opened again gets its port back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_does_not_wait_for_a_member_who_is_gone() {
    let dir = base("stopfast");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let ed = manager();
    let eroot = ed.join(&link, "Bo", &dir.join("bo")).await.unwrap();
    let ann_port = port(&host, &hroot);
    ed.stop(&eroot, false).await.unwrap();
    // Ann's app notices and keeps trying to reach Bo.
    tokio::time::sleep(Duration::from_secs(5)).await;
    std::fs::write(hroot.join("notes.tex"), "Saved just before closing.\n").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let t = Instant::now();
    host.stop(&hroot, false).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(1), "stopping took {:?}", t.elapsed());
    host.resume(&hroot).await.unwrap();
    assert_eq!(port(&host, &hroot), ann_port, "the same port after reopening at once");
    ed.resume(&eroot).await.unwrap();
    wait_until("Bo gets Ann's last save", || text(&eroot.join("notes.tex")) == "Saved just before closing.\n").await;
    ed.stop(&eroot, true).await.unwrap();
    host.stop(&hroot, true).await.unwrap();
}

/// Sets up a host and a member for two VellTeX windows (`agent/test/collab-two-apps.mjs`, run by CI
/// on Linux and macOS): run once with `VT_CI_ROLE=host` and once with `VT_CI_ROLE=member`, at the
/// same time, each with the `VELLTEX_TEST_PROFILE` of its window and the same `VT_CI_DIR`. The host
/// shares `<dir>/A-projects/Paper` and writes an invite link to `<dir>/link.txt`; the member joins
/// into `<dir>/B-projects` and writes its folder to `<dir>/member-root.txt`. Both then stop, leaving
/// sessions the windows resume when they open the projects.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn two_apps_setup() {
    let (Some(role), Some(dir)) = (std::env::var("VT_CI_ROLE").ok(), std::env::var_os("VT_CI_DIR").map(PathBuf::from)) else {
        return;
    };
    let wait_for = |what: &str, f: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(180), "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let m = Manager { use_trash: false, ..Default::default() };
    if role == "host" {
        let root = dir.join("A-projects").join("Paper");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.tex"), "\\documentclass{article}\n\\begin{document}\nShared by two windows.\n\\end{document}\n").unwrap();
        std::fs::write(root.join("notes.tex"), "Notes.\n").unwrap();
        m.share(&root, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
        let link = m.invite(&root, MemberRole::Editor).await.unwrap();
        std::fs::write(dir.join("link.txt.part"), link).unwrap();
        std::fs::rename(dir.join("link.txt.part"), dir.join("link.txt")).unwrap();
        tokio::task::block_in_place(|| wait_for("the member has the project", &|| dir.join("member-root.txt").exists()));
        m.stop(&root, false).await.unwrap();
        std::fs::write(dir.join("host-root.txt"), root.to_string_lossy().as_bytes()).unwrap();
    } else {
        tokio::task::block_in_place(|| wait_for("the invite link", &|| dir.join("link.txt").exists()));
        let link = std::fs::read_to_string(dir.join("link.txt")).unwrap();
        let root = m.join(&link, "Bo", &dir.join("B-projects")).await.unwrap();
        wait_until("the project arrives", || text(&root.join("notes.tex")) == "Notes.\n").await;
        m.stop(&root, false).await.unwrap();
        std::fs::write(dir.join("member-root.txt"), root.to_string_lossy().as_bytes()).unwrap();
    }
}

/// Bo is removed while Bo and Di are offline, and the host then goes offline too. Bo comes back
/// with an app that skips the member-list check (as a modified copy could) and Di comes back:
/// Di holds everything back from Bo until it has compared its list with the host's, then drops Bo.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_back_online_checks_the_list_before_syncing() {
    let dir = base("listcheck");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let bo = Manager { skips_list_check: true, ..manager() };
    let broot = bo.join(&link, "Bo", &dir.join("bo")).await.unwrap();
    let di = manager();
    let droot = di.join(&link, "Di", &dir.join("di")).await.unwrap();
    let (ann_id, bo_id, di_id) = (st(&host, &hroot).my_id, st(&bo, &broot).my_id, st(&di, &droot).my_id);
    wait_until("Bo and Di are connected directly", || connected(&bo, &broot, &di_id) && connected(&di, &droot, &bo_id)).await;

    bo.stop(&broot, false).await.unwrap();
    di.stop(&droot, false).await.unwrap();
    host.remove_member(&hroot, &bo_id, false).unwrap();
    let removed_version = st(&host, &hroot).roster_version;
    host.stop(&hroot, false).await.unwrap();
    std::fs::write(broot.join("notes.tex"), "Written after the removal.\n").unwrap();
    bo.resume(&broot).await.unwrap();
    di.resume(&droot).await.unwrap();
    wait_until("Bo and Di are connected again", || connected(&di, &droot, &bo_id)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!text(&droot.join("notes.tex")).contains("after the removal"), "nothing from Bo before Di has checked its list");
    // The host is back before Di stops waiting for it.
    host.resume(&hroot).await.unwrap();
    wait_until("Di drops Bo from its list", || {
        let s = st(&di, &droot);
        s.roster_version == removed_version && s.members.unwrap_or_default().iter().all(|m| m.id != bo_id)
    })
    .await;
    wait_until("Di is cut off from Bo", || !connected(&di, &droot, &bo_id)).await;
    wait_until("Di is connected to Ann", || connected(&di, &droot, &ann_id)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!text(&droot.join("notes.tex")).contains("after the removal"));
    assert!(!text(&hroot.join("notes.tex")).contains("after the removal"));
    // Edits flow as usual afterwards.
    std::fs::write(droot.join("main.tex"), "After the check.\n").unwrap();
    wait_until("Ann gets Di's edit", || text(&hroot.join("main.tex")) == "After the check.\n").await;
}

/// With the host away, members who come back sync with each other once they have waited for it,
/// and not before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_host_members_sync_after_waiting_for_it() {
    let dir = base("listwait");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let bo = manager();
    let broot = bo.join(&link, "Bo", &dir.join("bo")).await.unwrap();
    let di = manager();
    let droot = di.join(&link, "Di", &dir.join("di")).await.unwrap();
    let (bo_id, di_id) = (st(&bo, &broot).my_id, st(&di, &droot).my_id);
    wait_until("Bo and Di are connected directly", || connected(&bo, &broot, &di_id) && connected(&di, &droot, &bo_id)).await;

    host.stop(&hroot, false).await.unwrap();
    bo.stop(&broot, false).await.unwrap();
    di.stop(&droot, false).await.unwrap();
    let t = Instant::now();
    bo.resume(&broot).await.unwrap();
    di.resume(&droot).await.unwrap();
    std::fs::write(broot.join("notes.tex"), "Written while the host is away.\n").unwrap();
    wait_until("Di gets Bo's edit", || text(&droot.join("notes.tex")) == "Written while the host is away.\n").await;
    assert!(t.elapsed() + Duration::from_secs(1) >= LIST_WAIT, "synced after {:?}, before waiting for the host", t.elapsed());
}

/// A co-host who comes back online admits nobody until it has compared its member list: a link
/// the host renewed meanwhile does not let anyone in through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cohost_back_online_admits_only_with_a_checked_list() {
    let dir = base("listadmit");
    let hroot = dir.join("host/Paper");
    project(&hroot);
    let host = manager();
    host.share(&hroot, "Ann", RelayChoice::Off, SyncMode::Mesh).await.unwrap();
    let link = host.invite(&hroot, MemberRole::Editor).await.unwrap();
    let co = manager();
    let croot = co.join(&link, "Co", &dir.join("co")).await.unwrap();
    let co_id = st(&co, &croot).my_id;
    host.set_role(&hroot, &co_id, MemberRole::CoHost).unwrap();
    host.set_cohost_perms(&hroot, &co_id, CoHostPerms { invite: true, remove: false, roles: false }).unwrap();
    wait_until("Co may invite", || st(&co, &croot).my_role == "coHost" && co.running(&croot).is_some_and(|s| s.invites.lock().is_some())).await;
    let old = co.invite(&croot, MemberRole::Editor).await.unwrap();

    co.stop(&croot, false).await.unwrap();
    host.renew_invites(&hroot).unwrap();
    host.stop(&hroot, false).await.unwrap();
    co.resume(&croot).await.unwrap();
    let eve = manager();
    let eroot = dir.join("eve");
    let (joined, _) = tokio::join!(eve.join(&old, "Eve", &eroot), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        host.resume(&hroot).await.unwrap();
    });
    let err = joined.expect_err("a link renewed while Co was away").to_string();
    assert!(err.contains("no longer valid"), "{err}");
    assert!(st(&host, &hroot).members.unwrap_or_default().iter().all(|m| m.name != "Eve"));
}
